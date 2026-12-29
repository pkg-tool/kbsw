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

// A focus action can borrow Rust output buffers or select a TIS source.
// Cancel a queued action on timeout. An action already executing must
// finish before its caller releases those buffers.
static bool runBefore(dispatch_queue_t queue, dispatch_time_t deadline, dispatch_block_t operation) {
    NSObject *gate = [NSObject new];
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block dispatch_block_t pending = operation;
    dispatch_async(queue, ^{
        @autoreleasepool {
            @synchronized (gate) {
                if (pending) pending();
                pending = nil;
            }
        }
        dispatch_semaphore_signal(done);
    });
    if (dispatch_semaphore_wait(done, deadline) == 0) return true;
    @synchronized (gate) {
        bool completed = !pending;
        pending = nil;
        return completed;
    }
}

static bool onMainForFocus(dispatch_block_t operation) {
    if (NSThread.isMainThread) {
        onMain(operation);
        return true;
    }
    return runBefore(dispatch_get_main_queue(), dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_MSEC),
                     operation);
}

#ifdef KBD53_NATIVE_CHECK
bool kbd53_check_focus_timeout(void) {
    // The test queue cannot run the first action until after cancellation.
    // No AppKit queue, TIS input source or external editor is affected.
    dispatch_queue_t queue = dispatch_queue_create("kbd53.test.focus", DISPATCH_QUEUE_SERIAL);
    __block unsigned edits = 0;
    dispatch_suspend(queue);
    bool ran = runBefore(queue, DISPATCH_TIME_NOW, ^{ edits++; });
    dispatch_resume(queue);
    dispatch_sync(queue, ^{});
    if (ran || edits) return false;
    return runBefore(queue, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), ^{ edits++; }) &&
           edits == 1;
}
#endif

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

@class Kbd53Watch;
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
@property(weak) Kbd53Watch *session;
@property BOOL active;
@property BOOL sleeping;
@property BOOL authorized;
@property BOOL secureInput;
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
@interface Kbd53Watch : NSObject
@property(strong) NSNotificationCenter *center;
@property(strong) NSMutableArray *tokens;
@property(strong) NSLock *gate;
@property(weak) Kbd53Desktop *desktop;
@property const void *context;
@property void (*notify)(const void *);
- (BOOL)invalidate;
- (void)remove;
@end

@interface Kbd53Activation : Kbd53Watch
@property(strong) dispatch_queue_t registrations;
@property BOOL stopped;
@property pid_t desiredPid;
@property NSTimeInterval retryAfter;
@property(atomic) uint64_t epoch;
@property AXObserverRef observer;
- (void)requestPid:(pid_t)pid force:(BOOL)force;
@end

static bool sessionReady(Kbd53Desktop *desktop) {
    return desktop.active && !desktop.sleeping;
}

static pid_t frontExternalPid(Kbd53Desktop *desktop) {
    if (!sessionReady(desktop) || !desktop.authorized ||
        !AXIsProcessTrusted() || IsSecureEventInputEnabled()) return 0;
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
        watch.desiredPid == frontExternalPid(desktop))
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

@implementation Kbd53Watch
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

- (void)remove {
    for (id token in self.tokens) [self.center removeObserver:token];
    [self.tokens removeAllObjects];
    if (self.desktop.session == self) {
        self.desktop.session = nil;
        self.desktop.active = NO;
    }
}
@end

@implementation Kbd53Activation
- (void)remove {
    [super remove];
    self.stopped = YES;
    if (self.desktop.activation == self) self.desktop.activation = nil;
    [self requestPid:0 force:YES];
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

- (BOOL)tracksPid:(pid_t)pid {
    return self.desiredPid == pid &&
        (!self.retryAfter || NSProcessInfo.processInfo.systemUptime < self.retryAfter);
}

- (void)attach:(AXObserverRef)created pid:(pid_t)pid epoch:(uint64_t)epoch {
    if (!created || self.epoch != epoch || frontExternalPid(self.desktop) != pid) {
        // A slow app can miss the first registration. Retry on a later
        // focus sample, without hammering apps that lack AX notifications.
        if (self.epoch == epoch)
            self.retryAfter = NSProcessInfo.processInfo.systemUptime + 1.0;
        if (created) [self retire:created];
        return;
    }
    self.observer = created;
    CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(created), kCFRunLoopCommonModes);
}

- (void)requestPid:(pid_t)pid force:(BOOL)force {
    if (self.stopped && pid != 0) return;
    if (!force && [self tracksPid:pid]) return;
    self.desiredPid = pid;
    self.retryAfter = 0;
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
        dispatch_async(dispatch_get_main_queue(), ^{
            [self attach:created pid:pid epoch:epoch];
        });
    });
}
@end

// A service may start after the previous session lost the console.
static bool onConsole(void) {
    @autoreleasepool {
        NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
        return [session[(__bridge id)kCGSessionOnConsoleKey] boolValue] &&
            [session[(__bridge id)kCGSessionLoginDoneKey] boolValue];
    }
}

static bool observeSession(Kbd53Watch *watch) {
    __weak Kbd53Watch *weakWatch = watch;
    for (NSNotificationName name in @[NSWorkspaceSessionDidResignActiveNotification,
                                      NSWorkspaceSessionDidBecomeActiveNotification,
                                      NSWorkspaceWillSleepNotification,
                                      NSWorkspaceDidWakeNotification]) {
        id token = [watch.center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
            usingBlock:^(NSNotification *note) {
                Kbd53Watch *current = weakWatch;
                Kbd53Desktop *desktop = current.desktop;
                if (!desktop || desktop.session != current) return;
                // Wake and user activation are independent. Wake must never
                // re-enable a session that lost the console during sleep.
                if ([note.name isEqual:NSWorkspaceWillSleepNotification])
                    desktop.sleeping = YES;
                else if ([note.name isEqual:NSWorkspaceDidWakeNotification])
                    desktop.sleeping = NO;
                else
                    desktop.active = [note.name isEqual:NSWorkspaceSessionDidBecomeActiveNotification];
                [current invalidate];
                // A wake can arrive without a prior sleep notification.
                // Reattach on the next verified sample even for the same PID.
                [desktop.activation requestPid:0 force:NO];
            }];
        if (!token) return false;
        [watch.tokens addObject:token];
    }
    return true;
}

static bool observeActivation(Kbd53Activation *watch) {
    watch.registrations = dispatch_queue_create("kbd53.focus", DISPATCH_QUEUE_SERIAL);
    __weak Kbd53Activation *weakWatch = watch;
    id token = [watch.center addObserverForName:NSWorkspaceDidActivateApplicationNotification
        object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            (void)note;
            Kbd53Activation *active = weakWatch;
            if ([active invalidate])
                [active requestPid:frontExternalPid(active.desktop) force:YES];
        }];
    if (!token) return false;
    [watch.tokens addObject:token];
    watch.desktop.activation = watch;
    [watch requestPid:frontExternalPid(watch.desktop) force:YES];
    return true;
}

void *kbd53_desktop_watch(void *handle, bool session, const void *context, void (*notify)(const void *)) {
    __block void *result = NULL;
    onMain(^{
        Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
        Kbd53Watch *watch = session ? [Kbd53Watch new] : [Kbd53Activation new];
        watch.center = NSWorkspace.sharedWorkspace.notificationCenter;
        watch.tokens = [NSMutableArray array];
        watch.gate = [NSLock new];
        watch.desktop = desktop;
        watch.context = context;
        watch.notify = notify;
        if (session) {
            desktop.session = watch;
            // Only an explicit resignation waits for an activation event.
            // The console can still be coming up at login. Poll it again
            // with permissions until the first verified focus is available.
            desktop.active = YES;
            desktop.authorized = onConsole();
        }
        if (!(session ? observeSession(watch) : observeActivation((Kbd53Activation *)watch))) {
            [watch remove];
            return;
        }
        result = (__bridge_retained void *)watch;
    });
    return result;
}

void kbd53_desktop_unwatch(void *subscription) {
    @autoreleasepool {
        Kbd53Watch *watch = CFBridgingRelease(subscription);
        [watch.gate lock];
        watch.context = NULL;
        [watch.gate unlock];
        // Keep the refcon alive until its source has been detached on the
        // same run loop that delivers events. Late replies lose their epoch.
        releaseOnMain(^{ [watch remove]; });
    }
}

// Keep session indices stable even if TIS reorders its list. A changed set
// of identifiers or key maps invalidates the decoder and injector together.
// Only edits and explicit layout queries pay for enumeration.
static bool matchingSources(Kbd53Desktop *desktop, NSDictionary *sources) {
    if (desktop.keyboard != LMGetKbdType() || sources.count != desktop.identifiers.count)
        return false;
    for (NSString *identifier in desktop.identifiers) {
        id item = sources[identifier];
        if (!item || ![desktop.maps[identifier] isEqualToData:layoutData(item)])
            return false;
    }
    return true;
}

static NSDictionary<NSString *, id> *checkedSources(Kbd53Desktop *desktop) {
    NSDictionary *sources = enabledSources(nil);
    return sources && matchingSources(desktop, sources) ? sources : nil;
}

// Only an observed mismatch (0) requires rebuilding the snapshot. A
// delayed main queue or unavailable TIS list (-1) vetoes this edit alone.
NSInteger kbd53_desktop_check_layouts(void *handle) {
    __block NSInteger status = -1;
    onMainForFocus(^{
        NSDictionary *sources = enabledSources(nil);
        if (sources) status = matchingSources((__bridge Kbd53Desktop *)handle, sources);
    });
    return status;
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
    __block NSInteger index = -2;
    onMainForFocus(^{ index = currentIndex((__bridge Kbd53Desktop *)handle); });
    return index;
}

// Work on another application's accessibility tree can time out. Run these
// IPC calls on the service thread, never the main queue or event tap.
// Routine focus checks only inspect object identities and subroles.
static bool isElement(id value) {
    return value && CFGetTypeID((__bridge CFTypeRef)value) == AXUIElementGetTypeID();
}

typedef enum { FocusSample, CaretProbe, WriteBatch } FocusPurpose;

static bool externalFocus(pid_t pid, id *window, id *field, FocusPurpose purpose) {
    const float timeout = purpose == CaretProbe ? 0.005f : purpose == WriteBatch ? 0.04f : 0.12f;
    AXUIElementRef app = AXUIElementCreateApplication(pid);
    if (!app) return false;
    if (AXUIElementSetMessagingTimeout(app, timeout) != kAXErrorSuccess) {
        CFRelease(app);
        return false;
    }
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
        // A bounded probe must never change the process-wide AX timeout.
        if (purpose != FocusSample) return false;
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
    if (AXUIElementSetMessagingTimeout(element, timeout) != kAXErrorSuccess) return false;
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

static bool recordAccess(Kbd53Desktop *desktop, bool allowed, bool secure, bool local) {
    // Secure Input always vetoes the edit. Only changes observed outside
    // our own Settings count towards the external session's history.
    bool externalSecure = local ? desktop.secureInput : secure;
    if (desktop.authorized != allowed || desktop.secureInput != externalSecure) {
        desktop.authorized = allowed;
        desktop.secureInput = externalSecure;
        [desktop.session invalidate];
        [desktop.activation requestPid:0 force:NO];
    }
    return allowed && !secure;
}

// Check TCC without requesting access. A missing AX object, a restricted
// field or opening Settings is not a permission transition.
bool kbd53_access_granted(void) {
    return AXIsProcessTrusted() && CGPreflightListenEventAccess() && CGPreflightPostEventAccess();
}

static bool canEdit(Kbd53Desktop *desktop, pid_t pid) {
    if (!sessionReady(desktop)) return false;
    bool allowed = onConsole() && kbd53_access_granted();
    return recordAccess(desktop, allowed, IsSecureEventInputEnabled(), pid == getpid());
}

#ifdef KBD53_NATIVE_CHECK
static void countTransition(const void *context) {
    ++*(unsigned *)context;
}

// Use a private notification center. Never post to the workspace or ask
// for access. Exercise the same registration and teardown as the service.
bool kbd53_check_session(void) {
    if (!NSThread.isMainThread) return false;
    __weak Kbd53Watch *released;
    @autoreleasepool {
        unsigned calls = 0;
        Kbd53Desktop *desktop = [Kbd53Desktop new];
        Kbd53Watch *watch = [Kbd53Watch new];
        released = watch;
        watch.center = [NSNotificationCenter new];
        watch.tokens = [NSMutableArray array];
        watch.gate = [NSLock new];
        watch.desktop = desktop;
        watch.context = &calls;
        watch.notify = countTransition;
        desktop.session = watch;
        desktop.active = YES;
        // Login can be incomplete when the observer is registered. A
        // successful resample must recover without a workspace notification.
        if (recordAccess(desktop, false, false, false) || calls ||
            !recordAccess(desktop, true, false, false) || calls != 1) return false;
        calls = 0;
        desktop.generation = 0;
        desktop.observedSource = 2;
        desktop.field = [NSObject new];
        if (!observeSession(watch)) return false;
        NSNotificationCenter *center = watch.center;
        [center postNotificationName:NSWorkspaceDidActivateApplicationNotification object:nil];
        if (calls || !desktop.field) return false;
        [center postNotificationName:NSWorkspaceWillSleepNotification object:nil];
        if (sessionReady(desktop) || desktop.field || desktop.observedSource >= 0) return false;
        [center postNotificationName:NSWorkspaceSessionDidResignActiveNotification object:nil];
        [center postNotificationName:NSWorkspaceDidWakeNotification object:nil];
        if (sessionReady(desktop)) return false;
        [center postNotificationName:NSWorkspaceSessionDidBecomeActiveNotification object:nil];
        if (!sessionReady(desktop) || calls != 4 || desktop.generation != 4) return false;
        Kbd53Activation *activation = [Kbd53Activation new];
        activation.desiredPid = 42;
        activation.epoch = 2;
        // Failed registrations only affect the current request. A failed
        // one may retry the same PID when the backoff expires.
        [activation attach:NULL pid:42 epoch:1];
        if (activation.retryAfter || ![activation tracksPid:42]) return false;
        [activation attach:NULL pid:42 epoch:2];
        if (!activation.retryAfter || ![activation tracksPid:42] ||
            [activation tracksPid:43]) return false;
        activation.retryAfter = -1;
        if ([activation tracksPid:42]) return false;
        desktop.activation = activation;
        [center postNotificationName:NSWorkspaceDidWakeNotification object:nil];
        if (!sessionReady(desktop) || activation.desiredPid || calls != 5) return false;
        calls = 0;
        if (recordAccess(desktop, false, false, false) ||
            recordAccess(desktop, false, false, false) ||
            !recordAccess(desktop, true, false, false) || calls != 2) return false;
        if (recordAccess(desktop, true, true, true) ||
            !recordAccess(desktop, true, false, true) || calls != 2) return false;
        if (recordAccess(desktop, true, true, false) ||
            recordAccess(desktop, true, true, false) ||
            !recordAccess(desktop, true, false, false) || calls != 4) return false;
        kbd53_desktop_unwatch((__bridge_retained void *)watch);
        [center postNotificationName:NSWorkspaceSessionDidBecomeActiveNotification object:nil];
        if (calls != 4 || sessionReady(desktop) || watch.tokens.count) return false;
    }
    return released == nil;
}
#endif

// Capture the foreground process on the main queue, resolve remote objects
// outside it, then recheck the foreground process before reading/changing TIS.
// Zero always means that editing is blocked.
static bool withFocus(void *handle, FocusAction action) {
    @autoreleasepool {
        __block pid_t pid = 0;
        __block uint64_t generation;
        if (!onMainForFocus(^{
            Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
            pid_t active = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
            if (canEdit(desktop, active)) pid = active;
            generation = desktop.generation;
        })) return false;
        bool local = pid == getpid();
        id remoteWindow = nil, remoteField = nil;
        bool usable = pid > 0 && (local || externalFocus(pid, &remoteWindow, &remoteField, FocusSample));
        return onMainForFocus(^{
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
            pid_t activePid = active.processIdentifier;
            bool allowed = canEdit(desktop, activePid);
            Kbd53Activation *activation = desktop.activation;
            if (!usable || !window || !field || generation != desktop.generation ||
                !allowed || activePid != pid) {
                desktop.window = nil;
                desktop.field = nil;
                if (generation == desktop.generation)
                    desktop.inspectedGeneration = desktop.generation;
                [activation requestPid:(allowed && activePid > 0 && activePid != getpid() ? activePid : 0)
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
    *index = -1;
    if (bundle && size) bundle[0] = 0;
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

// Never fetch AXValue or AXSelectedText for an automatic correction. A
// missing range (-2) allows the service to rely on an explicit boundary.
// Failures, selections and multiple cursors (-1) veto that fallback.
static NSInteger caretOffset(AXError countError, CFIndex count, AXError error, CFTypeRef value) {
    if (countError == kAXErrorSuccess ? count < 0 || count > 1 : !unavailableAttribute(countError))
        return -1;
    if (unavailableAttribute(error)) return -2;
    CFRange range;
    if (error != kAXErrorSuccess || !value || CFGetTypeID(value) != AXValueGetTypeID() ||
        !AXValueGetValue((AXValueRef)value, kAXValueTypeCFRange, &range) ||
        range.location < 0 || range.length != 0)
        return -1;
    return range.location;
}

#ifdef KBD53_NATIVE_CHECK
// Use local AX values only. No connection to an application is needed.
bool kbd53_check_caret_offsets(void) {
    CFRange range = CFRangeMake(9, 0);
    AXValueRef caret = AXValueCreate(kAXValueTypeCFRange, &range);
    range.length = 1;
    AXValueRef selected = AXValueCreate(kAXValueTypeCFRange, &range);
    bool valid = caret && selected &&
        caretOffset(kAXErrorSuccess, 1, kAXErrorSuccess, caret) == 9 &&
        caretOffset(kAXErrorAttributeUnsupported, 0, kAXErrorSuccess, caret) == 9 &&
        caretOffset(kAXErrorSuccess, 1, kAXErrorSuccess, selected) == -1 &&
        caretOffset(kAXErrorSuccess, 2, kAXErrorSuccess, caret) == -1 &&
        caretOffset(kAXErrorSuccess, 2, kAXErrorNoValue, NULL) == -1 &&
        caretOffset(kAXErrorCannotComplete, 0, kAXErrorSuccess, caret) == -1 &&
        caretOffset(kAXErrorSuccess, 1, kAXErrorCannotComplete, NULL) == -1 &&
        caretOffset(kAXErrorSuccess, 1, kAXErrorSuccess, kCFBooleanFalse) == -1 &&
        caretOffset(kAXErrorSuccess, 0, kAXErrorNoValue, NULL) == -2;
    if (caret) CFRelease(caret);
    if (selected) CFRelease(selected);
    return valid;
}
#endif

// A delayed main-queue block retains only its inputs. It cannot grant an
// edit, even if it eventually finds the expected field.
static bool confirmBefore(dispatch_time_t deadline, dispatch_block_t confirm) {
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool { confirm(); }
        dispatch_semaphore_signal(done);
    });
    return dispatch_semaphore_wait(done, deadline) == 0;
}

static id currentCaretField(pid_t pid, id window, id field, FocusPurpose purpose) {
    id currentWindow = nil, currentField = nil;
    if (!externalFocus(pid, &currentWindow, &currentField, purpose) ||
        !sameObject(window, currentWindow, false) || !sameObject(field, currentField, false))
        return nil;
    return currentField;
}

// A write checks the same field identity as a caret probe, including the
// secure subrole. It must not depend on offsets changing during delivery.
static NSInteger inspectField(void *handle, uint64_t expected, FocusPurpose purpose) {
    @autoreleasepool {
        bool readOffset = purpose == CaretProbe;
        if ((readOffset && !expected) || NSThread.isMainThread) return -1;
        Kbd53Desktop *desktop = (__bridge Kbd53Desktop *)handle;
        // Keep typing probes at 5 + 30 ms. A partial replacement is costly,
        // so allow two 60 Hz frames per main-queue check or AX call. A batch
        // needs two of each, bounded by one 160 ms deadline.
        dispatch_time_t initial = dispatch_time(DISPATCH_TIME_NOW, (readOffset ? 5 : 40) * NSEC_PER_MSEC);
        dispatch_time_t deadline = dispatch_time(initial, (readOffset ? 30 : 120) * NSEC_PER_MSEC);
        __block pid_t pid = 0;
        __block uint64_t generation = expected;
        __block id window = nil, field = nil;
        dispatch_block_t confirm = ^{
            pid = 0;
            if (!generation) generation = desktop.inspectedGeneration;
            pid_t active = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
            if (!canEdit(desktop, active) || !generation ||
                desktop.generation != generation || desktop.inspectedGeneration != generation ||
                !desktop.window || !desktop.field ||
                desktop.pid != active ||
                desktop.observedSource < 0 || currentIndex(desktop) != desktop.observedSource)
                return;
            if (desktop.pid == getpid()) {
                NSWindow *own = NSApp.keyWindow;
                if (own != desktop.window || own.firstResponder != desktop.field ||
                    isSecureResponder(own.firstResponder)) return;
            } else {
                window = desktop.window;
                field = desktop.field;
            }
            pid = desktop.pid;
        };
        if (!confirmBefore(initial, confirm) || pid <= 0) return -1;
        if (pid == getpid()) return -2;

        // Use fresh AX wrappers for the short timeouts. Neither a stale
        // field nor a focus change during the read can authorize an edit.
        id focused = currentCaretField(pid, window, field, purpose);
        if (!focused) return -1;
        if (!readOffset) return confirmBefore(deadline, confirm) && pid > 0 ? -2 : -1;
        CFIndex count = 0;
        AXError countError = AXUIElementGetAttributeValueCount(
            (__bridge AXUIElementRef)focused, kAXSelectedTextRangesAttribute, &count);
        CFTypeRef value = NULL;
        AXError error = AXUIElementCopyAttributeValue(
            (__bridge AXUIElementRef)focused, kAXSelectedTextRangeAttribute, &value);
        NSInteger offset = caretOffset(countError, count, error, value);
        if (value) CFRelease(value);
        if (offset == -1 || !currentCaretField(pid, window, field, purpose)) return -1;
        return confirmBefore(deadline, confirm) && pid > 0 ? offset : -1;
    }
}

NSInteger kbd53_desktop_caret(void *handle, uint64_t expected) {
    return inspectField(handle, expected, CaretProbe);
}

bool kbd53_desktop_can_write(void *handle) {
    return inspectField(handle, 0, WriteBatch) != -1;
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
        if (!withFocus(handle, confirm) || !valid) return -1;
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
            if (!withFocus(handle, confirm) || !valid) return -1;
            AXError error = AXUIElementCopyAttributeValue(field, kAXSelectedTextAttribute, &text);
            CFRange after;
            valid = error == kAXErrorSuccess && text && CFGetTypeID(text) == CFStringGetTypeID() &&
                    CFStringGetLength(text) == length &&
                    selectionRange(field, capacity, &after) == length && after.location == range.location;
        }
        if (valid && !withFocus(handle, confirm)) valid = false;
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
    return index >= 0 && kbd53_desktop_check_layouts((__bridge void *)desktop) == 0 &&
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
