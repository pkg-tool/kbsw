// The NSStatusItem lives independently of the visible egui window. Menu actions
// enqueue commands and never wait for the keyboard service on the main thread.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

typedef void (*Action)(int);

@interface Kbd53Menu : NSObject
@property(weak) NSWindow *window;
@property(strong) NSStatusItem *item;
@property(strong) NSMenuItem *power;
@property(strong) NSMenuItem *automatic;
@property(strong) NSMenuItem *shortcut;
@property Action dispatch;
@end

static Kbd53Menu *menu;
static NSString *const ShowSettings = @"io.github.kbd53.ui.showSettings";

@implementation Kbd53Menu
- (void)show:(id)sender {
    [NSApp activateIgnoringOtherApps:YES];
    if (self.window.isMiniaturized)
        [self.window deminiaturize:nil];
    [self.window makeKeyAndOrderFront:nil];
    self.window.contentView.needsDisplay = YES;
}
- (void)reopen:(NSAppleEventDescriptor *)event withReplyEvent:(NSAppleEventDescriptor *)reply {
    [self show:nil];
}
- (void)powerAction:(id)sender { self.dispatch(1); }
- (void)autoAction:(id)sender { self.dispatch(2); }
- (void)quit:(id)sender { self.dispatch(3); }
- (NSMenuItem *)add:(NSString *)title action:(SEL)action {
    NSMenuItem *entry = [self.item.menu addItemWithTitle:title action:action keyEquivalent:@""];
    entry.target = self;
    return entry;
}
@end

// A second invocation of the CLI or --autostart should not start a second
// event tap. This notification only reveals the existing settings window.
bool kbd53_running(bool reveal) {
    @autoreleasepool {
        NSString *identifier = NSBundle.mainBundle.bundleIdentifier;
        if (!identifier) return false;
        NSArray *apps = [NSRunningApplication runningApplicationsWithBundleIdentifier:identifier];
        for (NSRunningApplication *app in apps) {
            if (app.processIdentifier == NSRunningApplication.currentApplication.processIdentifier)
                continue;
            if (reveal)
                [NSDistributedNotificationCenter.defaultCenter postNotificationName:ShowSettings
                    object:nil userInfo:nil deliverImmediately:YES];
            return true;
        }
        return false;
    }
}

void kbd53_menu_install(void *nsView, Action dispatch) {
    NSWindow *window = ((__bridge NSView *)nsView).window;
    menu = [Kbd53Menu new];
    menu.window = window;
    menu.dispatch = dispatch;
    menu.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    menu.item.button.image = [NSImage imageWithSystemSymbolName:@"keyboard" accessibilityDescription:@"kbd53"];
    menu.item.button.toolTip = @"kbd53";
    if (!menu.item.button.image) menu.item.button.title = @"kbd53";
    menu.item.menu = [NSMenu new];
    menu.item.menu.autoenablesItems = NO;
    menu.shortcut = [menu add:@"Исправление слова" action:NULL];
    menu.shortcut.enabled = NO;
    menu.automatic = [menu add:@"Автоисправление" action:@selector(autoAction:)];
    menu.automatic.enabled = NO;
    menu.power = [menu add:@"Запустить" action:@selector(powerAction:)];
    menu.power.enabled = NO;
    [menu.item.menu addItem:NSMenuItem.separatorItem];
    [menu add:@"Настройки…" action:@selector(show:)];
    [menu add:@"Завершить kbd53" action:@selector(quit:)];
    [NSDistributedNotificationCenter.defaultCenter addObserver:menu selector:@selector(show:)
        name:ShowSettings object:nil];
    [NSAppleEventManager.sharedAppleEventManager setEventHandler:menu
        andSelector:@selector(reopen:withReplyEvent:) forEventClass:kCoreEventClass
        andEventID:kAEReopenApplication];
}

// eframe orders the window front after rendering the first frame at login.
void kbd53_hide(void) {
    dispatch_async(dispatch_get_main_queue(), ^{ [menu.window orderOut:nil]; });
}

void kbd53_quit(void) {
    dispatch_async(dispatch_get_main_queue(), ^{ [NSApp terminate:nil]; });
}

void kbd53_menu_update(bool running, bool paused, bool automatic, bool ready, const char *hint, bool reveal) {
    @autoreleasepool {
        NSString *title = [NSString stringWithUTF8String:hint];
        dispatch_async(dispatch_get_main_queue(), ^{
            menu.shortcut.title = title;
            menu.automatic.state = automatic ? NSControlStateValueOn : NSControlStateValueOff;
            menu.automatic.enabled = running;
            menu.power.title = running ? (paused ? @"Продолжить" : @"Пауза") : @"Запустить";
            menu.power.enabled = running || ready;
            menu.item.button.appearsDisabled = !running || paused;
            if (reveal) [menu show:nil];
        });
    }
}

unsigned kbd53_permissions(void) {
    @autoreleasepool {
        return (CGPreflightListenEventAccess() ? 1u : 0u) |
            (AXIsProcessTrusted() && CGPreflightPostEventAccess() ? 2u : 0u);
    }
}

// Request only the access selected explicitly in settings.
void kbd53_request(bool listen, bool openSettings) {
    if (!openSettings) {
        if (listen) {
            CGRequestListenEventAccess();
        } else if (AXIsProcessTrusted()) {
            CGRequestPostEventAccess();
        } else {
            NSDictionary *options = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
            AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options);
        }
        return;
    }
    NSString *section = listen ? @"Privacy_ListenEvent" : @"Privacy_Accessibility";
    NSString *base = @"x-apple.systempreferences:com.apple.preference.security?";
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:[base stringByAppendingString:section]]];
}
