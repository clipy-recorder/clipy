// The Mac half of the permission guide (permission_guide.rs): where the System
// Settings window is, and dragging Clipy's own app bundle out of our panel into
// its privacy list. Policy and placement live in Rust.
#import <AppKit/AppKit.h>

static NSString *const kSettingsBundle = @"com.apple.systempreferences";

// Where System Settings is: 0 not running (it quits with its window), 1 running
// but out of sight, 2 on screen, with its largest ordinary window as top-left
// based points (`out`: x, y, width, height) and whether it is the frontmost app
// (`front`). Window bounds need no Screen Recording grant; titles would.
int clipy_settings_window(double *out, int *front) {
  @autoreleasepool {
    NSRunningApplication *settings =
        [NSRunningApplication runningApplicationsWithBundleIdentifier:kSettingsBundle].firstObject;
    if (!settings) return 0;
    pid_t pid = settings.processIdentifier;
    *front = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier == pid;
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    double best = 0;
    for (NSDictionary *info in windows) {
      if ([info[(id)kCGWindowOwnerPID] intValue] != pid) continue;
      if ([info[(id)kCGWindowLayer] intValue] != 0) continue;
      CGRect bounds;
      if (!CGRectMakeWithDictionaryRepresentation(
              (__bridge CFDictionaryRef)info[(id)kCGWindowBounds], &bounds)) continue;
      // An alert ("Quit & Reopen") is a window of its own, and smaller.
      if (bounds.size.width < 400 || bounds.size.height < 300) continue;
      double area = bounds.size.width * bounds.size.height;
      if (area <= best) continue;
      best = area;
      out[0] = bounds.origin.x;
      out[1] = bounds.origin.y;
      out[2] = bounds.size.width;
      out[3] = bounds.size.height;
    }
    return best > 0 ? 2 : 1;
  }
}

@interface ClipyAppDragSource : NSObject <NSDraggingSource>
@property(nonatomic, assign) void (*ended)(int dropped);
@end

@implementation ClipyAppDragSource
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
  // Never Move: letting go over a Finder window must not relocate the app.
  return context == NSDraggingContextOutsideApplication
             ? (NSDragOperationCopy | NSDragOperationLink | NSDragOperationGeneric)
             : NSDragOperationNone;
}
- (BOOL)ignoreModifierKeysForDraggingSession:(NSDraggingSession *)session {
  return YES;
}
- (void)draggingSession:(NSDraggingSession *)session
           endedAtPoint:(NSPoint)point
              operation:(NSDragOperation)operation {
  if (self.ended) self.ended(operation != NSDragOperationNone);
}
@end

// Starts dragging the app at `path` from under the pointer. Main thread, while
// the mouse button is still down; returns 0 when it is not. `ended` is called
// once, with whether something accepted the drop.
int clipy_drag_app(void *window_ptr, const char *path, void (*ended)(int dropped)) {
  @autoreleasepool {
    if (!(NSEvent.pressedMouseButtons & 1)) return 0;
    NSWindow *window = (__bridge NSWindow *)window_ptr;
    NSView *view = window.contentView;
    NSString *file = [NSString stringWithUTF8String:path];
    if (!view || !file) return 0;

    static ClipyAppDragSource *source;
    if (!source) source = [ClipyAppDragSource new];
    source.ended = ended;

    NSPoint at = window.mouseLocationOutsideOfEventStream;
    // The page asked for this over IPC, so the click itself is long gone.
    NSEvent *event = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
                                        location:at
                                   modifierFlags:0
                                       timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:window.windowNumber
                                         context:nil
                                     eventNumber:0
                                      clickCount:1
                                        pressure:1];
    NSImage *icon = [NSWorkspace.sharedWorkspace iconForFile:file];
    icon.size = NSMakeSize(40, 40);
    NSDraggingItem *item =
        [[NSDraggingItem alloc] initWithPasteboardWriter:[NSURL fileURLWithPath:file]];
    NSPoint in = [view convertPoint:at fromView:nil];
    [item setDraggingFrame:NSMakeRect(in.x - 20, in.y - 20, 40, 40) contents:icon];
    NSDraggingSession *session = [view beginDraggingSessionWithItems:@[ item ]
                                                               event:event
                                                              source:source];
    session.animatesToStartingPositionsOnCancelOrFail = YES;
    return 1;
  }
}
