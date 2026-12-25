// Only the main queue touches AppKit, TIS and the retained focus identity.
// The keyboard service runs on a worker and never owns an AppKit object.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <unistd.h>

static void onMain(dispatch_block_t operation) {
    dispatch_block_t scoped = ^{ @autoreleasepool { operation(); } };
    if (NSThread.isMainThread)
        scoped();
    else
        dispatch_sync(dispatch_get_main_queue(), scoped);
}

@interface Kbd53Desktop : NSObject
@property(copy) NSArray *sources;
@property(copy) NSArray<NSString *> *identifiers;
@property NSInteger observedSource;
@property(strong) id window;
@property(strong) id field;
@property pid_t pid;
@property uint64_t generation;
@end
@implementation Kbd53Desktop
@end

// Keep the enabled layout order returned by TIS. Input methods may have
// a backing layout but the keys they compose do not correspond to its text.
void *kbd53_desktop_open(size_t *count) {
    __block void *result = NULL;
    onMain(^{
        NSDictionary *filter = @{
            (__bridge id)kTISPropertyInputSourceType: (__bridge id)kTISTypeKeyboardLayout,
            (__bridge id)kTISPropertyInputSourceIsSelectCapable: @YES,
        };
        NSArray *enabled = CFBridgingRelease(TISCreateInputSourceList(
            (__bridge CFDictionaryRef)filter, false));
        NSMutableArray *sources = [NSMutableArray array];
        NSMutableArray *identifiers = [NSMutableArray array];
        for (id item in enabled) {
            TISInputSourceRef source = (__bridge TISInputSourceRef)item;
            NSString *identifier = (__bridge NSString *)TISGetInputSourceProperty(
                source, kTISPropertyInputSourceID);
            if (!identifier.length || [identifiers containsObject:identifier] ||
                !TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData))
                continue;
            [sources addObject:item];
            [identifiers addObject:identifier];
        }
        Kbd53Desktop *desktop = [Kbd53Desktop new];
        desktop.sources = sources;
        desktop.identifiers = identifiers;
        desktop.observedSource = -1;
        *count = sources.count;
        result = (__bridge_retained void *)desktop;
    });
    return result;
}

void kbd53_desktop_close(void *handle) {
    onMain(^{ (void)CFBridgingRelease(handle); });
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
        if (index >= desktop.sources.count)
            return;
        TISInputSourceRef source = (__bridge TISInputSourceRef)desktop.sources[index];
        CFDataRef data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        NSArray<NSString *> *languages = (__bridge NSArray *)TISGetInputSourceProperty(
            source, kTISPropertyInputSourceLanguages);
        NSString *language = languages.firstObject;
        if (!data || CFDataGetLength(data) < (CFIndex)sizeof(UCKeyboardLayout) ||
            !language.length ||
            ![language getCString:map->language maxLength:sizeof(map->language)
                          encoding:NSUTF8StringEncoding] ||
            ![desktop.identifiers[index] getCString:map->identifier
                                           maxLength:sizeof(map->identifier)
                                            encoding:NSUTF8StringEncoding])
            return;
        const UCKeyboardLayout *layout = (const UCKeyboardLayout *)CFDataGetBytePtr(data);
        UInt32 keyboard = LMGetKbdType();
        for (UInt16 key = 0; key < 128; ++key) {
            map->levels[key][0] = character(layout, key, 0, keyboard);
            map->levels[key][1] = character(layout, key, shiftKey >> 8, keyboard);
        }
        result = true;
    });
    return result;
}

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

typedef void (^FocusAction)(Kbd53Desktop *, uint64_t, NSString *);

// Capture the foreground process on the main queue, resolve remote objects
// outside it, then recheck the foreground process before reading/changing TIS.
// Zero always means that editing is blocked.
static void withFocus(void *handle, FocusAction action) {
    @autoreleasepool {
        __block pid_t pid = 0;
        onMain(^{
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
                if ([responder isKindOfClass:NSSecureTextField.class] ||
                    ([responder isKindOfClass:NSTextView.class] &&
                     [((NSTextView *)responder).delegate isKindOfClass:NSSecureTextField.class]))
                    field = nil;
            }
            if (!usable || !window || !field || !AXIsProcessTrusted() ||
                IsSecureEventInputEnabled() || active.processIdentifier != pid) {
                desktop.window = nil;
                desktop.field = nil;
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

bool kbd53_desktop_select(void *handle, size_t index, uint64_t expected) {
    __block bool selected = false;
    withFocus(handle, ^(Kbd53Desktop *desktop, uint64_t current, NSString *app) {
        (void)app;
        if (!expected || current != expected || index >= desktop.sources.count ||
            desktop.observedSource < 0 || currentIndex(desktop) != desktop.observedSource)
            return;
        TISInputSourceRef source = (__bridge TISInputSourceRef)desktop.sources[index];
        selected = TISSelectInputSource(source) == noErr;
    });
    return selected;
}
