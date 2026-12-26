// Native checks only. Deliver borrowed events directly to an offscreen view.
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <stdio.h>

static bool applyEvents(NSTextView *editor, CGEventRef const *events, size_t count,
                        NSUInteger backspaces) {
    if (!count || count % 2) return false;
    for (size_t i = 0; i < count; ++i) {
        NSEvent *event = [NSEvent eventWithCGEvent:events[i]];
        if (!event || event.type != (i % 2 ? NSEventTypeKeyUp : NSEventTypeKeyDown))
            return false;
        // Deleting a selection first can leave the same final text. Assert
        // that only caret edits and undo have an actual Backspace prefix.
        if ((event.keyCode == 0x33) != (i / 2 < backspaces)) return false;
        if (event.type == NSEventTypeKeyDown) {
            // Fixtures use single-unit characters. Check the first key
            // that fails and distinguish an ignored delete from a bad map.
            NSRange before = editor.selectedRange;
            bool erase = i / 2 < backspaces;
            NSUInteger expected = erase ? before.location - 1 : before.location + 1;
            [editor keyDown:event];
            if (editor.selectedRange.location != expected || editor.selectedRange.length) {
                fprintf(stderr, "NSTextView key #%zu (0x%x, %zu characters): "
                                "caret %zu, expected %zu\n", i / 2, event.keyCode,
                        event.characters.length, editor.selectedRange.location, expected);
                return false;
            }
        } else {
            [editor keyUp:event];
        }
    }
    return true;
}

static bool matches(NSTextView *editor, NSString *text, NSUInteger caret) {
    NSRange selection = editor.selectedRange;
    if (!editor.window.visible && !editor.hasMarkedText &&
        NSEqualRanges(selection, NSMakeRange(caret, 0)) &&
        [editor.string compare:text options:NSLiteralSearch] == NSOrderedSame)
        return true;
    fprintf(stderr, "NSTextView: length %zu (expected %zu), range %zu+%zu (expected %zu+0), "
                    "marked=%d visible=%d\n",
            editor.string.length, text.length, selection.location, selection.length, caret,
            editor.hasMarkedText, editor.window.visible);
    return false;
}

const char *kbd53_check_text_view(const char *before, const char *after, bool selected,
                                  CGEventRef const *edit, size_t editCount,
                                  CGEventRef const *undo, size_t undoCount) {
    if (!NSThread.isMainThread) return "AppKit requires the main thread";
    @autoreleasepool {
        @try {
            [NSApplication sharedApplication];
            NSRect frame = NSMakeRect(0, 0, 640, 100);
            NSWindow *window = [[NSWindow alloc] initWithContentRect:frame
                styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:YES];
            window.releasedWhenClosed = NO;
            NSTextView *editor = [[NSTextView alloc] initWithFrame:frame];
            editor.richText = NO;
            editor.smartInsertDeleteEnabled = NO;
            editor.automaticTextReplacementEnabled = NO;
            editor.automaticSpellingCorrectionEnabled = NO;
            editor.automaticTextCompletionEnabled = NO;
            editor.continuousSpellCheckingEnabled = NO;
            window.contentView = editor;
            if (![window makeFirstResponder:editor] || window.firstResponder != editor ||
                window.visible)
                return "could not focus the offscreen text view";

            // NSString offsets are UTF-16. Keep an emoji before the range and
            // intact neighbors on both sides through correction and undo.
            NSString *prefix = @"📎 hello [";
            NSString *start = [NSString stringWithUTF8String:before];
            NSString *end = [NSString stringWithUTF8String:after];
            NSString *original = [NSString stringWithFormat:@"%@%@] world", prefix, start];
            NSString *corrected = [NSString stringWithFormat:@"%@%@] world", prefix, end];
            editor.string = original;
            NSUInteger caret = prefix.length + start.length;
            editor.selectedRange = selected ? NSMakeRange(prefix.length, start.length)
                                            : NSMakeRange(caret, 0);
            // All edited fixtures use single-unit characters. The non-BMP
            // prefix tests offsets only and is never part of the edit.
            if (!applyEvents(editor, edit, editCount, selected ? 0 : start.length))
                return "invalid replacement event";
            if (!matches(editor, corrected, prefix.length + end.length))
                return "wrong text or caret after replacement";
            if (!applyEvents(editor, undo, undoCount, end.length)) return "invalid undo event";
            if (!matches(editor, original, caret)) return "wrong text or caret after undo";
            return NULL;
        } @catch (NSException *exception) {
            // Objective-C exceptions cannot cross the Rust FFI boundary.
            fprintf(stderr, "NSTextView raised %s\n", exception.name.UTF8String);
            return "AppKit exception while editing the offscreen document";
        }
    }
}
