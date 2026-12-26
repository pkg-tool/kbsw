// The NSStatusItem lives independently of the visible egui window. Menu actions
// enqueue commands and never wait for the keyboard service on the main thread.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>

typedef void (*Action)(int);

@interface Kbd53Menu : NSObject <NSMenuDelegate>
@property(weak) NSWindow *window;
@property(strong) NSStatusItem *item;
@property(strong) NSMenuItem *power;
@property(strong) NSMenuItem *restart;
@property(strong) NSMenuItem *automatic;
@property(strong) NSMenuItem *shortcut;
@property(strong) NSMenuItem *hint;
@property(strong) NSMenuItem *settings;
@property(strong) NSMenuItem *quitItem;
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
- (void)sourcesChanged:(NSNotification *)notification { self.dispatch(4); }
// A distributed notification can be missed while suspended. Opening the
// menu requests the same asynchronous check even if the window stays hidden.
- (void)menuWillOpen:(NSMenu *)sender { self.dispatch(4); }
- (void)restartAction:(id)sender {
    self.restart.enabled = NO;
    self.dispatch(5);
}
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

void kbd53_menu_install(void *nsView, Action dispatch, bool english) {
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
    menu.item.menu.delegate = menu;
    menu.shortcut = [menu add:(english ? @"Word fix" : @"Исправление слова") action:NULL];
    menu.shortcut.enabled = NO;
    menu.automatic = [menu add:(english ? @"Auto-correct" : @"Автоисправление") action:@selector(autoAction:)];
    menu.automatic.enabled = NO;
    menu.power = [menu add:(english ? @"Start" : @"Запустить") action:@selector(powerAction:)];
    menu.power.enabled = NO;
    menu.restart = [menu add:@"" action:@selector(restartAction:)];
    menu.restart.hidden = YES;
    menu.restart.enabled = NO;
    menu.hint = [menu add:@"" action:NULL];
    menu.hint.enabled = NO;
    menu.hint.hidden = YES;
    [menu.item.menu addItem:NSMenuItem.separatorItem];
    menu.settings = [menu add:(english ? @"Settings…" : @"Настройки…") action:@selector(show:)];
    menu.quitItem = [menu add:(english ? @"Quit kbd53" : @"Завершить kbd53") action:@selector(quit:)];
    [NSDistributedNotificationCenter.defaultCenter addObserver:menu selector:@selector(show:)
        name:ShowSettings object:nil];
    [NSDistributedNotificationCenter.defaultCenter addObserver:menu selector:@selector(sourcesChanged:)
        name:(__bridge NSString *)kTISNotifyEnabledKeyboardInputSourcesChanged object:nil];
    [NSAppleEventManager.sharedAppleEventManager setEventHandler:menu
        andSelector:@selector(reopen:withReplyEvent:) forEventClass:kCoreEventClass
        andEventID:kAEReopenApplication];
}

// eframe orders the window front after rendering the first frame at login.
void kbd53_hide(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (menu) [menu.window orderOut:nil];
    });
}

void kbd53_quit(void) {
    dispatch_async(dispatch_get_main_queue(), ^{ [NSApp terminate:nil]; });
}

void kbd53_menu_update(bool running, bool paused, bool automatic, bool ready, bool layoutsChanged,
                       const char *hint, const char *notice, bool hasOffer,
                       bool english, bool reveal) {
    @autoreleasepool {
        NSString *title = hint ? ([NSString stringWithUTF8String:hint] ?: @"") : @"";
        NSString *note = notice ? ([NSString stringWithUTF8String:notice] ?: @"") : @"";
        dispatch_block_t apply = ^{
            // Worker::new can enqueue an update before install() finishes if setup fails.
            if (!menu) return;
            menu.shortcut.title = title;
            menu.automatic.title = english ? @"Auto-correct" : @"Автоисправление";
            menu.automatic.state = automatic ? NSControlStateValueOn : NSControlStateValueOff;
            menu.automatic.enabled = running;
            menu.power.title = running
                ? (paused
                    ? (english ? @"Resume" : @"Продолжить")
                    : (english ? @"Pause" : @"Пауза"))
                : (english ? @"Start" : @"Запустить");
            menu.power.enabled = running || ready;
            menu.restart.title = english ? @"Restart service" : @"Перезапустить службу";
            menu.restart.hidden = !layoutsChanged;
            menu.restart.enabled = layoutsChanged && running && !paused && ready;
            menu.hint.title = note;
            menu.hint.hidden = !note.length;
            menu.settings.title = hasOffer
                ? (english
                    ? @"Settings · suggestion in Rules…"
                    : @"Настройки · есть предложение в «Правила»…")
                : (english ? @"Settings…" : @"Настройки…");
            menu.quitItem.title = english ? @"Quit kbd53" : @"Завершить kbd53";
            if (menu.item.button.image) {
                menu.item.button.imagePosition = hasOffer ? NSImageLeading : NSImageOnly;
                menu.item.button.title = hasOffer ? @"•" : @"";
            } else {
                menu.item.button.imagePosition = NSNoImage;
                menu.item.button.title = hasOffer ? @"kbd53 •" : @"kbd53";
            }
            menu.item.button.toolTip = hasOffer
                ? (english ? @"kbd53 · suggestion in Rules" : @"kbd53 · есть предложение в «Правила»")
                : @"kbd53";
            if (layoutsChanged) menu.item.button.toolTip = title;
            menu.item.button.appearsDisabled = !running || paused || layoutsChanged;
            if (reveal) [menu show:nil];
        };
        // The worker never waits for AppKit. --check-ui already owns the
        // main thread and can inspect the resulting menu synchronously.
        if (NSThread.isMainThread) apply();
        else dispatch_async(dispatch_get_main_queue(), apply);
    }
}

// Only --check-ui calls this, with the menu wired to a private test channel.
// Exercise the actual target and selector without opening a menu or posting input.
bool kbd53_check_menu(bool changed, bool paused, bool canRestart, bool english) {
    if (!NSThread.isMainThread || !menu || menu.item.menu.delegate != menu) return false;
    NSString *power = paused ? (english ? @"Resume" : @"Продолжить") : (english ? @"Pause" : @"Пауза");
    if (!menu.power.enabled || ![menu.power.title isEqualToString:power] ||
        menu.restart.hidden == changed || menu.restart.enabled != canRestart)
        return false;
    if (!changed)
        return [menu.shortcut.title containsString:@"Shift"] && [menu.shortcut.title containsString:@"Option"];
    NSString *title = english ? @"Keyboard layouts changed" : @"Раскладки изменились";
    if (![menu.shortcut.title isEqualToString:title] || menu.hint.hidden == paused)
        return false;
    if (!canRestart) return true;
    if (menu.restart.target != menu || menu.restart.action != @selector(restartAction:))
        return false;
    [menu.item.menu.delegate menuWillOpen:menu.item.menu];
    return [NSApp sendAction:menu.restart.action to:menu.restart.target from:menu.restart] &&
        !menu.restart.enabled;
}

unsigned kbd53_permissions(void) {
    @autoreleasepool {
        return (CGPreflightListenEventAccess() ? 1u : 0u) |
            (AXIsProcessTrusted() ? 2u : 0u) |
            (CGPreflightPostEventAccess() ? 4u : 0u);
    }
}

// Request only the access selected explicitly in settings.
void kbd53_request(unsigned permission, bool openSettings) {
    if (!openSettings) {
        if (permission == 0) {
            CGRequestListenEventAccess();
        } else if (permission == 1) {
            NSDictionary *options = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
            AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options);
        } else if (permission == 2 && AXIsProcessTrusted()) {
            CGRequestPostEventAccess();
        }
        return;
    }
    NSString *section = permission == 0 ? @"Privacy_ListenEvent" : @"Privacy_Accessibility";
    NSString *base = @"x-apple.systempreferences:com.apple.preference.security?";
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:[base stringByAppendingString:section]]];
}
