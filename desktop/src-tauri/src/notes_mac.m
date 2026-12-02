// Native macOS AppKit helpers for the Speaker Notes window (`notes_window.rs`).
// Ensures the window activates Clipy cleanly on macOS 14+/15 and promotes
// its WKWebView to key/firstResponder so typing, shortcuts and right-click
// context menus work reliably even after opening from menu-bar or HUD state.
#import <AppKit/AppKit.h>
#import <objc/message.h>

static NSView * _Nullable find_wkwebview_in_view(NSView * _Nullable root) {
  if (!root) return nil;
  Class wkClass = NSClassFromString(@"WKWebView");
  if (wkClass && [root isKindOfClass:wkClass]) {
    return root;
  }
  for (NSView *subview in root.subviews) {
    NSView *found = find_wkwebview_in_view(subview);
    if (found) return found;
  }
  return nil;
}

static BOOL responder_is_inside_view(NSResponder * _Nullable responder, NSView * _Nullable target) {
  if (!responder || !target) return NO;
  if ([responder isKindOfClass:[NSView class]]) {
    return [(NSView *)responder isDescendantOf:target];
  }
  return NO;
}

void clipy_notes_activate_app(void) {
  @autoreleasepool {
    NSApplication *app = [NSApplication sharedApplication];
    SEL activateSel = NSSelectorFromString(@"activate");
    NSOperatingSystemVersion macos14 = {14, 0, 0};
    if ([NSProcessInfo.processInfo isOperatingSystemAtLeastVersion:macos14] &&
        activateSel && [app respondsToSelector:activateSel]) {
      ((void (*)(id, SEL))objc_msgSend)(app, activateSel);
      return;
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [app activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
  }
}

void clipy_notes_ensure_webview_first_responder(void *ns_window_ptr) {
  if (!ns_window_ptr) return;
  @autoreleasepool {
    NSWindow *window = (__bridge NSWindow *)ns_window_ptr;
    NSView *webView = find_wkwebview_in_view(window.contentView);
    if (!webView) return;
    if (window.initialFirstResponder != webView) {
      window.initialFirstResponder = webView;
    }
    if (!responder_is_inside_view(window.firstResponder, webView)) {
      [window makeFirstResponder:webView];
    }
  }
}

void clipy_notes_show(void *ns_window_ptr, int focus) {
  if (!ns_window_ptr) return;
  @autoreleasepool {
    NSWindow *window = (__bridge NSWindow *)ns_window_ptr;
    if (!focus) {
      [window orderFrontRegardless];
      clipy_notes_ensure_webview_first_responder(ns_window_ptr);
      return;
    }
    clipy_notes_activate_app();
    [window orderFrontRegardless];
    [window makeKeyAndOrderFront:nil];
    if (!window.isKeyWindow && window.canBecomeKeyWindow) {
      [window makeKeyWindow];
    }
    clipy_notes_ensure_webview_first_responder(ns_window_ptr);
  }
}

void clipy_notes_focus_if_needed(void *ns_window_ptr) {
  if (!ns_window_ptr) return;
  @autoreleasepool {
    NSWindow *window = (__bridge NSWindow *)ns_window_ptr;
    NSView *webView = find_wkwebview_in_view(window.contentView);
    BOOL appActive = [NSApplication sharedApplication].isActive;
    BOOL isKey = window.isKeyWindow;
    BOOL hasResponder = webView ? responder_is_inside_view(window.firstResponder, webView) : YES;
    if (appActive && isKey && hasResponder) {
      return;
    }
    if (!appActive) {
      clipy_notes_activate_app();
    }
    if (!isKey) {
      [window makeKeyAndOrderFront:nil];
      if (!window.isKeyWindow && window.canBecomeKeyWindow) {
        [window makeKeyWindow];
      }
    }
    clipy_notes_ensure_webview_first_responder(ns_window_ptr);
  }
}
