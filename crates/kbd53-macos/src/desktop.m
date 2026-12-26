// Only the main queue touches AppKit, TIS and the retained focus identity.
// The keyboard service runs on a worker and never owns an AppKit object.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <string.h>
#include <unistd.h>

size_t kbd53_preferred_languages(char *buffer, size_t capacity) {
    if (!buffer || !capacity) return 0;
    @autoreleasepool {
        size_t used = 0;
        for (NSString *language in NSLocale.preferredLanguages) {
            if (![language isKindOfClass:NSString.class]) continue;
            const char *raw = language.UTF8String;
            if (!raw || !*raw) continue;
            size_t len = strlen(raw);
            if (len > 64 || len != [language lengthOfBytesUsingEncoding:NSUTF8StringEncoding])
                continue;
            bool safe = true;
            for (size_t i = 0; safe && i < len; ++i) {
                unsigned char ch = (unsigned char)raw[i];
                if (ch <= 0x20 || ch >= 0x7f || ch == ':') safe = false;
            }
            if (!safe) continue;
            size_t needed = (used ? 1 : 0) + len;
            if (needed >= capacity - used) break;
            if (used) buffer[used++] = ':';
            memcpy(buffer + used, raw, len);
            used += len;
        }
        buffer[used] = '\0';
        return used;
    }
}

static void onMain(dispatch_block_t operation) {
    dispatch_block_t scoped = ^{ @autoreleasepool { operation(); } };
    if (NSThread.isMainThread)
        scoped();
    else
        dispatch_sync(dispatch_get_main_queue(), scoped);
}

// Mirrors keys::SystemShortcuts. CopySymbolicHotKeys lists system shortcuts
// only. Never register a temporary global key to probe other applications.
typedef struct {
    bool f12, shiftF12, f15, shiftF15;
} SystemShortcuts;

static SystemShortcuts symbolicKeys(NSArray *bindings) {
    SystemShortcuts keys = {0};
    for (NSDictionary *entry in bindings) {
        if (![entry isKindOfClass:NSDictionary.class]) continue;
        NSNumber *enabled = entry[(__bridge id)kHISymbolicHotKeyEnabled];
        NSNumber *code = entry[(__bridge id)kHISymbolicHotKeyCode];
        NSNumber *modifiers = entry[(__bridge id)kHISymbolicHotKeyModifiers];
        if (![enabled isKindOfClass:NSNumber.class] || !enabled.boolValue ||
            ![code isKindOfClass:NSNumber.class] || ![modifiers isKindOfClass:NSNumber.class])
            continue;
        // HIToolbox uses Carbon modifiers. Fn can be necessary to reach F12.
        UInt32 flags = modifiers.unsignedIntValue;
        if (flags & ~(shiftKey | rightShiftKey | kEventKeyModifierFnMask)) continue;
        bool shifted = (flags & (shiftKey | rightShiftKey)) != 0;
        switch (code.integerValue) {
            case kVK_F12:
                if (shifted) keys.shiftF12 = true;
                else keys.f12 = true;
                break;
            case kVK_F15:
                if (shifted) keys.shiftF15 = true;
                else keys.f15 = true;
                break;
        }
    }
    return keys;
}

bool kbd53_system_shortcuts(SystemShortcuts *out) {
    __block bool available = false;
    onMain(^{
        CFArrayRef entries = NULL;
        OSStatus status = CopySymbolicHotKeys(&entries);
        NSArray *bindings = CFBridgingRelease(entries);
        if (status == noErr && bindings) {
            *out = symbolicKeys(bindings);
            available = true;
        }
    });
    return available;
}

// Shutdown can coincide with AppKit leaving its run loop. Releasing a
// retained object on the main queue must never stall the service thread.
static void releaseOnMain(dispatch_block_t operation) {
    if (NSThread.isMainThread)
        onMain(operation);
    else
        dispatch_async(dispatch_get_main_queue(), ^{ @autoreleasepool { operation(); } });
}

@interface Kbd53Desktop : NSObject
@property(copy) NSArray<NSString *> *identifiers;
@property(copy) NSDictionary<NSString *, NSData *> *maps;
@property(copy) NSDictionary<NSString *, NSString *> *languages;
@property UInt32 keyboard;
@property NSInteger observedSource;
@property(strong) id window;
@property(strong) id field;
@property pid_t pid;
@property uint64_t generation;
@property uint64_t inspectedGeneration;
@property(weak) id activation;
@end
@implementation Kbd53Desktop
@end

static NSData *layoutData(id item) {
    return (__bridge NSData *)TISGetInputSourceProperty(
        (__bridge TISInputSourceRef)item, kTISPropertyUnicodeKeyLayoutData);
}

// Only the initial query supplies an order. Input methods may have a backing
// layout but the keys they compose do not correspond to its text.
static NSDictionary<NSString *, id> *enabledSources(NSMutableArray<NSString *> *order) {
    NSDictionary *filter = @{
        (__bridge id)kTISPropertyInputSourceType: (__bridge id)kTISTypeKeyboardLayout,
        (__bridge id)kTISPropertyInputSourceIsSelectCapable: @YES,
    };
    NSArray *enabled = CFBridgingRelease(TISCreateInputSourceList(
        (__bridge CFDictionaryRef)filter, false));
    if (!enabled) return nil;
    NSMutableDictionary *sources = [NSMutableDictionary dictionary];
    for (id item in enabled) {
        NSString *identifier = (__bridge NSString *)TISGetInputSourceProperty(
            (__bridge TISInputSourceRef)item, kTISPropertyInputSourceID);
        if (!identifier.length || sources[identifier] || !layoutData(item))
            continue;
        [order addObject:identifier];
        sources[identifier] = item;
    }
    return sources;
}

static Kbd53Desktop *makeDesktop(NSArray<NSString *> *identifiers,
                                NSDictionary<NSString *, id> *sources, UInt32 keyboard) {
    NSMutableDictionary *maps = [NSMutableDictionary dictionary];
    NSMutableDictionary *languages = [NSMutableDictionary dictionary];
    for (NSString *identifier in identifiers) {
        id item = sources[identifier];
        NSArray *names = (__bridge NSArray *)TISGetInputSourceProperty(
            (__bridge TISInputSourceRef)item, kTISPropertyInputSourceLanguages);
        languages[identifier] = names.firstObject;
        maps[identifier] = [layoutData(item) copy];
    }
    Kbd53Desktop *desktop = [Kbd53Desktop new];
    desktop.identifiers = identifiers;
    desktop.maps = maps;
    desktop.languages = languages;
    desktop.keyboard = keyboard;
    desktop.observedSource = -1;
    return desktop;
}

void *kbd53_desktop_open(size_t *count) {
    __block void *result = NULL;
    onMain(^{
        NSMutableArray *identifiers = [NSMutableArray array];
        NSDictionary *sources = enabledSources(identifiers);
        if (!sources) return;
        Kbd53Desktop *desktop = makeDesktop(identifiers, sources, LMGetKbdType());
        *count = sources.count;
        result = (__bridge_retained void *)desktop;
    });
    return result;
}

void kbd53_desktop_close(void *handle) {
    releaseOnMain(^{ (void)CFBridgingRelease(handle); });
}

// The run loop delivers workspace and AX events on the main queue. A serial
// queue handles potentially slow IPC with the foreground app. The gate only
// protects the Rust callback, which can be detached from a service thread.
@interface Kbd53Activation : NSObject
@property(strong) id token;
@property(strong) NSLock *gate;
@property(strong) dispatch_queue_t registrations;
@property(weak) Kbd53Desktop *desktop;
@property BOOL stopped;
@property const void *context;
@property void (*notify)(const void *);
@property pid_t desiredPid;
@property(atomic) uint64_t epoch;
@property AXObserverRef observer;
- (void)requestPid:(pid_t)pid force:(BOOL)force;
- (BOOL)invalidate;
@end

static pid_t frontExternalPid(void) {
    if (!AXIsProcessTrusted()) return 0;
    pid_t pid = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
    return pid > 0 && pid != getpid() ? pid : 0;
}

static void focusNotification(AXObserverRef observer, AXUIElementRef element,
                              CFStringRef notification, void *refcon) {
    (void)element;
    (void)notification;
    Kbd53Activation *watch = (__bridge Kbd53Activation *)refcon;
    Kbd53Desktop *desktop = watch.desktop;
    // Ignore duplicates while the worker is already fetching the new field.
    if (desktop && watch.observer == observer && desktop.generation == desktop.inspectedGeneration &&
        watch.desiredPid == frontExternalPid())
        [watch invalidate];
}

static AXObserverRef observeApp(pid_t pid, void *context) {
    AXObserverRef observer = NULL;
    if (!AXIsProcessTrusted() || AXObserverCreate(pid, focusNotification, &observer) != kAXErrorSuccess)
        return NULL;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    if (app) {
        AXUIElementSetMessagingTimeout(app, 0.12f);
        AXError window = AXObserverAddNotification(observer, app, kAXFocusedWindowChangedNotification, context);
        AXError field = AXObserverAddNotification(observer, app, kAXFocusedUIElementChangedNotification, context);
        CFRelease(app);
        // Some apps only implement one notification. Focus checks before
        // editing remain mandatory regardless of notification support.
        if (window == kAXErrorSuccess || field == kAXErrorSuccess)
            return observer;
    }
    CFRelease(observer);
    return NULL;
}

@implementation Kbd53Activation
- (BOOL)invalidate {
    Kbd53Desktop *desktop = self.desktop;
    if (!desktop || ![self.gate tryLock]) return NO;
    BOOL connected = self.context != NULL;
    if (connected) {
        desktop.window = nil;
        desktop.field = nil;
        desktop.pid = 0;
        desktop.observedSource = -1;
        desktop.generation++;
        self.notify(self.context);
    }
    [self.gate unlock];
    return connected;
}

- (void)retire:(AXObserverRef)observer {
    // The refcon is borrowed. Keep the subscription alive until the last
    // observer reference is released, even after shutdown on the main queue.
    dispatch_async(self.registrations, ^{
        __attribute__((objc_precise_lifetime)) Kbd53Activation *owner = self;
        CFRelease(observer);
        (void)owner;
    });
}

- (void)requestPid:(pid_t)pid force:(BOOL)force {
    if (self.stopped && pid != 0) return;
    if (!force && self.desiredPid == pid) return;
    self.desiredPid = pid;
    // A previous registration can finish after a rapid A → B → A switch.
    uint64_t epoch = ++self.epoch;
    AXObserverRef old = self.observer;
    if (old) {
        self.observer = NULL;
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(old), kCFRunLoopCommonModes);
        [self retire:old];
    }
    if (pid <= 0) return;
    dispatch_async(self.registrations, ^{
        if (self.epoch != epoch) return;
        AXObserverRef created = observeApp(pid, (__bridge void *)self);
        if (!created) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.epoch != epoch || frontExternalPid() != pid) {
                [self retire:created];
                return;
            }
            self.observer = created;
            CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(created), kCFRunLoopCommonModes);
        });
    });
}
@end

void *kbd53_desktop_watch(void *handle, const void *context, void (*notify)(const void *)) {
    __block void *result = NULL;
    onMain(^{
        Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
        Kbd53Activation *watch = [Kbd53Activation new];
        watch.gate = [NSLock new];
        watch.registrations = dispatch_queue_create("kbd53.focus", DISPATCH_QUEUE_SERIAL);
        watch.desktop = desktop;
        watch.context = context;
        watch.notify = notify;
        __weak Kbd53Activation *weakWatch = watch;
        watch.token = [NSWorkspace.sharedWorkspace.notificationCenter
            addObserverForName:NSWorkspaceDidActivateApplicationNotification object:nil
            queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
                (void)note;
                Kbd53Activation *active = weakWatch;
                if ([active invalidate])
                    [active requestPid:frontExternalPid() force:YES];
            }];
        if (watch.token) {
            desktop.activation = watch;
            [watch requestPid:frontExternalPid() force:YES];
            result = (__bridge_retained void *)watch;
        }
    });
    return result;
}

void kbd53_desktop_unwatch(void *subscription) {
    @autoreleasepool {
        Kbd53Activation *watch = CFBridgingRelease(subscription);
        [watch.gate lock];
        watch.context = NULL;
        [watch.gate unlock];
        // Keep the refcon alive until its source has been detached on the
        // same run loop that delivers events. Late replies lose their epoch.
        releaseOnMain(^{
            watch.stopped = YES;
            if (watch.desktop.activation == watch)
                watch.desktop.activation = nil;
            [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:watch.token];
            [watch requestPid:0 force:YES];
        });
    }
}

// Keep session indices stable even if TIS reorders its list. A changed set
// of identifiers or key maps invalidates the decoder and injector together.
// Only edits and explicit layout queries pay for enumeration.
static NSDictionary<NSString *, id> *checkedSources(Kbd53Desktop *desktop) {
    if (desktop.keyboard != LMGetKbdType()) return nil;
    NSDictionary *sources = enabledSources(nil);
    if (!sources || sources.count != desktop.identifiers.count) return nil;
    for (NSString *identifier in desktop.identifiers) {
        id item = sources[identifier];
        if (!item || ![desktop.maps[identifier] isEqualToData:layoutData(item)])
            return nil;
    }
    return sources;
}

bool kbd53_desktop_check_layouts(void *handle) {
    __block bool valid = false;
    onMain(^{ valid = checkedSources((__bridge Kbd53Desktop *)handle) != nil; });
    return valid;
}

// options=0 is intentional: forcing "no dead keys" would turn the first
// stroke of a composition into a fictitious character in the history.
static uint32_t character(const UCKeyboardLayout *layout, UInt16 key,
                          UInt32 modifiers, UInt32 keyboard) {
    UInt32 dead = 0;
    UniCharCount length = 0;
    UniChar text[2];
    if (UCKeyTranslate(layout, key, kUCKeyActionDown, modifiers, keyboard,
                       0, &dead, 2, &length, text) != noErr || dead != 0)
        return 0;
    if (length == 1)
        return text[0];
    if (length == 2 && CFStringIsSurrogateHighCharacter(text[0]) &&
        CFStringIsSurrogateLowCharacter(text[1]))
        return CFStringGetLongCharacterForSurrogatePair(text[0], text[1]);
    return 0;
}

// See SourceMap in desktop.rs. Zero denotes a level with no single scalar.
typedef struct {
    char identifier[256];
    char language[64];
    uint32_t levels[128][2];
} SourceMap;

bool kbd53_desktop_map(void *handle, size_t index, SourceMap *map) {
    __block bool result = false;
    onMain(^{
        Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
        if (index >= desktop.identifiers.count)
            return;
        NSString *identifier = desktop.identifiers[index];
        CFDataRef data = (__bridge CFDataRef)desktop.maps[identifier];
        NSString *language = desktop.languages[identifier];
        if (!data || CFDataGetLength(data) < (CFIndex)sizeof(UCKeyboardLayout) ||
            !language.length ||
            ![language getCString:map->language maxLength:sizeof(map->language)
                          encoding:NSUTF8StringEncoding] ||
            ![identifier getCString:map->identifier maxLength:sizeof(map->identifier)
                          encoding:NSUTF8StringEncoding])
            return;
        const UCKeyboardLayout *layout = (const UCKeyboardLayout *)CFDataGetBytePtr(data);
        UInt32 keyboard = desktop.keyboard;
        for (UInt16 key = 0; key < 128; ++key) {
            map->levels[key][0] = character(layout, key, 0, keyboard);
            map->levels[key][1] = character(layout, key, shiftKey >> 8, keyboard);
        }
        result = true;
    });
    return result;
}

#ifdef KBD53_NATIVE_CHECK
bool kbd53_check_symbolic_shortcuts(void) {
    if (!NSThread.isMainThread) return false;
    @autoreleasepool {
        // System Settings may vary between runners. Use deterministic
        // fixtures to verify the Carbon modifiers and dictionary format.
        NSDictionary *(^binding)(int, int, bool) = ^(int key, int flags, bool enabled) {
            return @{(__bridge id)kHISymbolicHotKeyCode: @(key),
                     (__bridge id)kHISymbolicHotKeyModifiers: @(flags),
                     (__bridge id)kHISymbolicHotKeyEnabled: @(enabled)};
        };
        SystemShortcuts keys = symbolicKeys(@[
            binding(kVK_F12, shiftKey | kEventKeyModifierFnMask, true),
            binding(kVK_F12, 0, false), binding(kVK_F12, controlKey, true),
            binding(kVK_F15, 0, true), binding(kVK_F15, cmdKey | shiftKey, true),
            binding(kVK_F15, shiftKey, false), binding(kVK_F11, 0, true), @{}
        ]);
        if (keys.f12 || !keys.shiftF12 || !keys.f15 || keys.shiftF15) return false;
        keys = symbolicKeys(@[binding(kVK_F12, 0, true), binding(kVK_F15, shiftKey, true)]);
        return keys.f12 && !keys.shiftF12 && !keys.f15 && keys.shiftF15;
    }
}

static id installedLayout(NSString *name) {
    NSDictionary *filter = @{
        (__bridge id)kTISPropertyInputSourceID: name,
        (__bridge id)kTISPropertyInputSourceType: (__bridge id)kTISTypeKeyboardLayout,
    };
    NSArray *matches = CFBridgingRelease(TISCreateInputSourceList(
        (__bridge CFDictionaryRef)filter, true));
    return matches.firstObject;
}

// Map inspection never enables or selects a source.
bool kbd53_reference_map(const char *identifier, UInt32 keyboard, SourceMap *map) {
    if (!NSThread.isMainThread) return false;
    @autoreleasepool {
        NSString *name = [NSString stringWithUTF8String:identifier];
        id item = installedLayout(name);
        if (!item || !layoutData(item)) return false;
        Kbd53Desktop *desktop = makeDesktop(@[name], @{name: item}, keyboard);
        return kbd53_desktop_map((__bridge void *)desktop, 0, map);
    }
}
#endif

static NSInteger currentIndex(Kbd53Desktop *desktop) {
    TISInputSourceRef current = TISCopyCurrentKeyboardInputSource();
    if (!current)
        return -1;
    NSString *identifier = (__bridge NSString *)TISGetInputSourceProperty(
        current, kTISPropertyInputSourceID);
    NSUInteger index = identifier ? [desktop.identifiers indexOfObject:identifier] : NSNotFound;
    CFRelease(current);
    return index == NSNotFound ? -1 : (NSInteger)index;
}

NSInteger kbd53_desktop_current(void *handle) {
    __block NSInteger index;
    onMain(^{ index = currentIndex((__bridge Kbd53Desktop *)handle); });
    return index;
}

// Work on another application's accessibility tree can time out. Run these
// IPC calls on the service thread, never the main queue or event tap.
// Routine focus checks only inspect object identities and subroles.
static bool isElement(id value) {
    return value && CFGetTypeID((__bridge CFTypeRef)value) == AXUIElementGetTypeID();
}

static bool externalFocus(pid_t pid, id *window, id *field) {
    const float timeout = 0.12f;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    if (!app) return false;
    AXUIElementSetMessagingTimeout(app, timeout);
    NSArray *keys = @[(__bridge id)kAXFocusedWindowAttribute, (__bridge id)kAXFocusedUIElementAttribute];
    CFArrayRef objects = NULL;
    AXError error = AXUIElementCopyMultipleAttributeValues(
        app, (__bridge CFArrayRef)keys, 0, &objects);
    CFRelease(app);
    NSArray *values = CFBridgingRelease(objects);
    if (error != kAXErrorSuccess || values.count != 2)
        return false;

    // Some panels have no focused window. An identifiable focused element
    // remains mandatory. Try the system-wide attribute for apps that lack it.
    id focused = values[1];
    if (!isElement(focused)) {
        AXUIElementRef global = AXUIElementCreateSystemWide();
        if (!global) return false;
        // This timeout also covers any further system-wide requests by kbd53.
        AXUIElementSetMessagingTimeout(global, timeout);
        CFTypeRef fallback = NULL;
        error = AXUIElementCopyAttributeValue(global, kAXFocusedUIElementAttribute, &fallback);
        CFRelease(global);
        focused = CFBridgingRelease(fallback);
        if (error != kAXErrorSuccess || !isElement(focused)) return false;
    }

    AXUIElementRef element = (__bridge AXUIElementRef)focused;
    pid_t owner = 0;
    if (AXUIElementGetPid(element, &owner) != kAXErrorSuccess || owner != pid)
        return false;
    AXUIElementSetMessagingTimeout(element, timeout);
    CFTypeRef subrole = NULL;
    error = AXUIElementCopyAttributeValue(element, kAXSubroleAttribute, &subrole);
    bool secure = subrole && CFEqual(subrole, kAXSecureTextFieldSubrole);
    if (subrole) CFRelease(subrole);
    if (secure || (error != kAXErrorSuccess && error != kAXErrorAttributeUnsupported &&
                   error != kAXErrorNoValue))
        return false;
    *window = isElement(values[0]) ? values[0] : focused;
    *field = focused;
    return true;
}

// The same external AX object can have a new wrapper on every call.
static bool sameObject(id previous, id next, bool local) {
    return previous == next || (!local && previous && next &&
        CFEqual((__bridge CFTypeRef)previous, (__bridge CFTypeRef)next));
}

static bool isSecureResponder(NSResponder *responder) {
    return [responder isKindOfClass:NSSecureTextField.class] ||
        ([responder isKindOfClass:NSTextView.class] &&
         [((NSTextView *)responder).delegate isKindOfClass:NSSecureTextField.class]);
}

#ifdef KBD53_NATIVE_CHECK
// Exercise the local responder classifier on the main thread without AX or windows.
bool kbd53_check_secure_fields(void) {
    if (!NSThread.isMainThread) return false;
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSSecureTextField *secure = [[NSSecureTextField alloc] initWithFrame:NSZeroRect];
        NSTextField *plain = [[NSTextField alloc] initWithFrame:NSZeroRect];
        NSTextView *editor = [[NSTextView alloc] initWithFrame:NSZeroRect];
        NSTextView *secureEditor = [[NSTextView alloc] initWithFrame:NSZeroRect];
        secureEditor.delegate = (id<NSTextViewDelegate>)secure;
        NSTextView *plainEditor = [[NSTextView alloc] initWithFrame:NSZeroRect];
        plainEditor.delegate = (id<NSTextViewDelegate>)plain;
        return isSecureResponder(secure) &&
            isSecureResponder(secureEditor) &&
            !isSecureResponder(plain) &&
            !isSecureResponder(editor) &&
            !isSecureResponder(plainEditor) &&
            !isSecureResponder(nil);
    }
}
#endif

typedef void (^FocusAction)(Kbd53Desktop *, uint64_t, NSString *);

// Capture the foreground process on the main queue, resolve remote objects
// outside it, then recheck the foreground process before reading/changing TIS.
// Zero always means that editing is blocked.
static void withFocus(void *handle, FocusAction action) {
    @autoreleasepool {
        __block pid_t pid = 0;
        __block uint64_t generation;
        onMain(^{
            generation = ((__bridge Kbd53Desktop *)handle).generation;
            if (AXIsProcessTrusted() && !IsSecureEventInputEnabled())
                pid = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
        });
        bool local = pid == getpid();
        id remoteWindow = nil, remoteField = nil;
        bool usable = pid > 0 && (local || externalFocus(pid, &remoteWindow, &remoteField));
        onMain(^{
            Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
            NSRunningApplication *active = NSWorkspace.sharedWorkspace.frontmostApplication;
            id window = remoteWindow, field = remoteField;
            if (local) {
                // A synchronous AX query to our own UI would deadlock.
                NSWindow *own = NSApp.keyWindow;
                NSResponder *responder = own.firstResponder;
                window = own;
                field = responder;
                if (isSecureResponder(responder))
                    field = nil;
            }
            bool trusted = AXIsProcessTrusted();
            pid_t activePid = active.processIdentifier;
            Kbd53Activation *activation = desktop.activation;
            if (!usable || !window || !field || generation != desktop.generation ||
                !trusted ||
                IsSecureEventInputEnabled() || activePid != pid) {
                desktop.window = nil;
                desktop.field = nil;
                if (generation == desktop.generation)
                    desktop.inspectedGeneration = desktop.generation;
                [activation requestPid:(trusted && activePid > 0 && activePid != getpid() ? activePid : 0)
                                 force:NO];
                action(desktop, 0, nil);
                return;
            }
            if (pid != desktop.pid || !sameObject(desktop.window, window, local) ||
                !sameObject(desktop.field, field, local)) {
                desktop.window = window;
                desktop.field = field;
                desktop.pid = pid;
                desktop.generation++;
            }
            desktop.inspectedGeneration = desktop.generation;
            [activation requestPid:(local ? 0 : pid) force:NO];
            action(desktop, desktop.generation, active.bundleIdentifier);
        });
    }
}

uint64_t kbd53_desktop_focus(void *handle, char *bundle, size_t size, NSInteger *index) {
    __block uint64_t token = 0;
    withFocus(handle, ^(Kbd53Desktop *desktop, uint64_t current, NSString *app) {
        token = current;
        if (bundle && size && ![app getCString:bundle maxLength:size encoding:NSUTF8StringEncoding])
            bundle[0] = 0;
        desktop.observedSource = token ? currentIndex(desktop) : -1;
        *index = desktop.observedSource;
    });
    return token;
}

static bool unavailableAttribute(AXError error) {
    return error == kAXErrorAttributeUnsupported || error == kAXErrorNoValue ||
           error == kAXErrorNotImplemented;
}

// Only an explicit manual correction may reach this path. Check the range
// before requesting any text. A multi-cursor edit would affect other ranges.
static NSInteger selectionRange(AXUIElementRef field, size_t capacity, CFRange *range) {
    CFTypeRef value = NULL;
    AXError error = AXUIElementCopyAttributeValue(field, kAXSelectedTextRangeAttribute, &value);
    bool valid = value && CFGetTypeID(value) == AXValueGetTypeID() &&
        AXValueGetValue((AXValueRef)value, kAXValueTypeCFRange, range);
    if (value) CFRelease(value);
    if (unavailableAttribute(error)) return 0;
    if (error != kAXErrorSuccess || !valid || range->location < 0 ||
        range->length < 0 || (size_t)range->length > capacity ||
        range->location > NSIntegerMax - range->length)
        return -1;

    CFIndex count = 0;
    error = AXUIElementGetAttributeValueCount(field, kAXSelectedTextRangesAttribute, &count);
    if (error == kAXErrorSuccess) {
        if (count < 0 || count > 1 || (!count && range->length)) return -1;
    } else if (!unavailableAttribute(error)) {
        return -1;
    }
    return range->length;
}

// Return the UTF-16 length, zero for absent/unsupported selections, and a
// negative value if falling back to the previous word could be destructive.
NSInteger kbd53_desktop_selection(void *handle, uint64_t expected, UniChar *buffer,
                                  size_t capacity, uint64_t *location) {
    @autoreleasepool {
        __block id focused = nil;
        __block bool valid = false;
        FocusAction confirm = ^(Kbd53Desktop *desktop, uint64_t current, NSString *app) {
            (void)app;
            valid = expected && current == expected && desktop.observedSource >= 0 &&
                    currentIndex(desktop) == desktop.observedSource;
            if (valid && desktop.pid != getpid()) focused = desktop.field;
        };
        withFocus(handle, confirm);
        if (!valid) return -1;
        if (!focused) return 0; // No remote AX query against our own UI.

        AXUIElementRef field = (__bridge AXUIElementRef)focused;
        CFRange range;
        NSInteger length = selectionRange(field, capacity, &range);
        if (length < 0) return -1;
        CFTypeRef text = NULL;
        if (length) {
            // Read-only documents can still expose a movable selection. Ask
            // about editability without fetching the contents of AXValue.
            Boolean writable = false;
            if (AXUIElementIsAttributeSettable(field, kAXValueAttribute, &writable) != kAXErrorSuccess ||
                !writable)
                return -1;
            // Range metadata can take multiple IPC round trips. Check secure
            // input and the focused object again before requesting any text.
            withFocus(handle, confirm);
            if (!valid) return -1;
            AXError error = AXUIElementCopyAttributeValue(field, kAXSelectedTextAttribute, &text);
            CFRange after;
            valid = error == kAXErrorSuccess && text && CFGetTypeID(text) == CFStringGetTypeID() &&
                    CFStringGetLength(text) == length &&
                    selectionRange(field, capacity, &after) == length && after.location == range.location;
        }
        if (valid) withFocus(handle, confirm);
        if (valid && length) {
            *location = (uint64_t)range.location;
            CFStringGetCharacters(text, CFRangeMake(0, length), buffer);
        }
        if (text) CFRelease(text);
        return valid ? length : -1;
    }
}

static bool selectSource(Kbd53Desktop *desktop, size_t index) {
    if (index >= desktop.identifiers.count || desktop.observedSource < 0) return false;
    id item = checkedSources(desktop)[desktop.identifiers[index]];
    return item && currentIndex(desktop) == desktop.observedSource &&
        TISSelectInputSource((__bridge TISInputSourceRef)item) == noErr;
}

bool kbd53_desktop_select(void *handle, size_t index, uint64_t expected) {
    __block bool selected = false;
    withFocus(handle, ^(Kbd53Desktop *desktop, uint64_t current, NSString *app) {
        (void)app;
        if (expected && current == expected)
            selected = selectSource(desktop, index);
    });
    return selected;
}

#ifdef KBD53_NATIVE_CHECK
static NSString *sourceID(id source) {
    if (!source) return nil;
    return (__bridge NSString *)TISGetInputSourceProperty(
        (__bridge TISInputSourceRef)source, kTISPropertyInputSourceID);
}

// Include input methods and palettes when checking restoration. The app's
// enabledSources() deliberately filters them out of the editable layouts.
static NSSet<NSString *> *enabledIDs(void) {
    NSArray *sources = CFBridgingRelease(TISCreateInputSourceList(NULL, false));
    if (!sources) return nil;
    NSMutableSet *ids = [NSMutableSet set];
    for (id source in sources) {
        NSString *name = sourceID(source);
        if (!name.length) return nil;
        [ids addObject:name];
    }
    return ids;
}

// Read the effective keyboard immediately after selection. No Quartz event
// or supplied Unicode string participates in this translation.
static bool checkCurrentY(Kbd53Desktop *desktop, NSString *target, NSString *expected) {
    id effective = CFBridgingRelease(TISCopyCurrentKeyboardLayoutInputSource());
    NSData *data = effective ? layoutData(effective) : nil;
    UInt32 keyboard = LMGetKbdType();
    const UCKeyboardLayout *layout = data.length >= sizeof(UCKeyboardLayout) ? data.bytes : NULL;
    uint32_t plain = layout ? character(layout, kVK_ANSI_Y, 0, keyboard) : 0;
    uint32_t shifted = layout ? character(layout, kVK_ANSI_Y, shiftKey >> 8, keyboard) : 0;
    // The selected source ID is checked separately. Compare the effective
    // map itself rather than guessing a keyboard variant from its name.
    bool sameMap = data && [desktop.maps[target] isEqualToData:data];
    if (sameMap && expected.length == 2 && plain == [expected characterAtIndex:0] &&
        shifted == [expected characterAtIndex:1]) return true;
    fprintf(stderr, "FAIL TIS target=%s effective=%s sameMap=%d keyboard=%u "
                    "Y=U+%04X Shift+Y=U+%04X expected=%s\n",
            target.UTF8String, sourceID(effective).UTF8String ?: "(none)", sameMap,
            (unsigned)keyboard, (unsigned)plain, (unsigned)shifted, expected.UTF8String ?: "(none)");
    return false;
}

static Kbd53Desktop *layoutSnapshot(void) {
    size_t count = 0;
    return (__bridge_transfer Kbd53Desktop *)kbd53_desktop_open(&count);
}

// Probe an ID which still exists. Selecting a removed ID would fail even
// without the stale-map guard. The current ID must remain unchanged.
static bool rejectsStaleSnapshot(Kbd53Desktop *desktop) {
    if (!desktop) return false;
    NSInteger index = currentIndex(desktop);
    desktop.observedSource = index;
    return index >= 0 && !kbd53_desktop_check_layouts((__bridge void *)desktop) &&
        !selectSource(desktop, (size_t)index) && currentIndex(desktop) == index;
}

static bool checkTransitions(Kbd53Desktop *desktop, NSArray<NSString *> *route,
                             NSDictionary<NSString *, NSString *> *keyY) {
    if (!desktop) return false;
    desktop.observedSource = currentIndex(desktop);
    // The first selection establishes the starting point. Each subsequent
    // step must use the same snapshot, even if TIS reorders its list.
    for (NSUInteger i = 0; i < route.count; ++i) {
        NSString *from = i ? route[i - 1] : @"initial";
        NSString *target = route[i];
        NSUInteger index = [desktop.identifiers indexOfObject:target];
        bool selected = selectSource(desktop, index);
        bool translated = selected && checkCurrentY(desktop, target, keyY[target]);
        NSString *actual = sourceID(CFBridgingRelease(TISCopyCurrentKeyboardInputSource()));
        desktop.observedSource = currentIndex(desktop);
        bool stable = checkedSources(desktop) != nil;
        if (!translated || !stable || ![target isEqualToString:actual] ||
            desktop.observedSource != (NSInteger)index) {
            fprintf(stderr, "FAIL TIS %s -> %s, selected=%d current=%s stable=%d\n",
                    from.UTF8String, target.UTF8String, selected, actual.UTF8String ?: "(none)", stable);
            return false;
        }
        if (i) fprintf(stderr, "PASS TIS %s -> %s Y/Shift+Y=%s\n",
                       from.UTF8String, target.UTF8String, keyY[target].UTF8String);
    }
    return true;
}

static bool checkTemporaryLayouts(void) {
    id original = CFBridgingRelease(TISCopyCurrentKeyboardInputSource());
    NSString *initial = sourceID(original);
    NSSet *before = enabledIDs();
    Kbd53Desktop *baseline = layoutSnapshot();
    if (!initial.length || ![before containsObject:initial] || !baseline || !checkedSources(baseline)) {
        fprintf(stderr, "FAIL TIS cannot snapshot current and enabled sources\n");
        return false;
    }
    NSString *abc = @"com.apple.keylayout.ABC";
    NSString *de = @"com.apple.keylayout.German";
    NSString *ru = @"com.apple.keylayout.Russian";
    NSMutableArray *added = [NSMutableArray arrayWithCapacity:3];
    Kbd53Desktop *expanded = nil;
    bool passed = false;
    @try {
        for (NSString *name in @[abc, de, ru]) {
            if ([before containsObject:name]) continue;
            id source = installedLayout(name);
            OSStatus status = source ? TISEnableInputSource((__bridge TISInputSourceRef)source) : paramErr;
            if (status != noErr) {
                fprintf(stderr, "FAIL TIS enable %s, status=%d\n", name.UTF8String, (int)status);
                return false;
            }
            [added addObject:source];
        }
        if (added.count && !rejectsStaleSnapshot(baseline)) {
            fprintf(stderr, "FAIL TIS stale snapshot after adding layouts\n");
            return false;
        }
        expanded = layoutSnapshot();
        passed = checkTransitions(expanded, @[abc, de, ru, abc, ru, de, abc],
                                  @{abc: @"yY", de: @"zZ", ru: @"нН"});
    } @finally {
        OSStatus status = TISSelectInputSource((__bridge TISInputSourceRef)original);
        if (status != noErr) {
            fprintf(stderr, "FAIL TIS restore %s, status=%d\n", initial.UTF8String, (int)status);
            passed = false;
        }
        for (id source in added.reverseObjectEnumerator) {
            status = TISDisableInputSource((__bridge TISInputSourceRef)source);
            if (status != noErr) {
                fprintf(stderr, "FAIL TIS disable %s, status=%d\n", sourceID(source).UTF8String, (int)status);
                passed = false;
            }
        }
        NSString *current = sourceID(CFBridgingRelease(TISCopyCurrentKeyboardInputSource()));
        if (![initial isEqualToString:current] || ![before isEqualToSet:enabledIDs()] ||
            !checkedSources(baseline)) {
            fprintf(stderr, "FAIL TIS current or enabled sources differ after cleanup\n");
            passed = false;
        } else {
            fprintf(stderr, "PASS TIS restored original current and enabled sources\n");
        }
        if (passed && added.count) {
            passed = rejectsStaleSnapshot(expanded);
            fprintf(stderr, "%s TIS stale snapshots after adding and removing layouts\n",
                    passed ? "PASS" : "FAIL");
        } else if (passed) {
            fprintf(stderr, "SKIP TIS stale snapshots (all test layouts already enabled)\n");
        }
    }
    return passed;
}

bool kbd53_check_tis_switches(void) {
    @autoreleasepool {
        @try {
            NSDictionary *env = NSProcessInfo.processInfo.environment;
            if (![env[@"KBD53_CI_LAYOUTS"] isEqualToString:@"1"]) return true;
            if (!NSThread.isMainThread || ![env[@"GITHUB_ACTIONS"] isEqualToString:@"true"] ||
                ![env[@"RUNNER_ENVIRONMENT"] isEqualToString:@"github-hosted"]) {
                fprintf(stderr, "FAIL TIS layout test requires a GitHub-hosted runner and main thread\n");
                return false;
            }
            return checkTemporaryLayouts();
        } @catch (NSException *exception) {
            fprintf(stderr, "FAIL TIS layout test raised %s\n", exception.name.UTF8String);
            return false;
        }
    }
}
#endif
