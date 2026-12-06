#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>

static NSError *BookmarkError(NSString *message) {
    return [NSError errorWithDomain:@"ClipyLocalBookmark"
                               code:1
                           userInfo:@{NSLocalizedDescriptionKey: message}];
}

static NSMutableDictionary<NSString *, NSURL *> *ActiveBookmarks(void) {
    static NSMutableDictionary<NSString *, NSURL *> *active = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        active = [NSMutableDictionary dictionary];
    });
    return active;
}

static NSString *NormalizedPathKey(NSURL *url) {
    NSString *path = url.path.stringByStandardizingPath;
    return path.length > 0 ? path : url.path;
}

static void RetainSecurityScopedAccess(NSURL *url, BOOL securityScoped) {
    if (!securityScoped || !url) return;
    NSString *key = NormalizedPathKey(url);
    if (key.length == 0) return;
    NSMutableDictionary<NSString *, NSURL *> *active = ActiveBookmarks();
    @synchronized(active) {
        if (active[key]) return;
        if ([url startAccessingSecurityScopedResource]) {
            active[key] = url;
        }
    }
}

static void ReleaseSecurityScopedPath(NSString *path) {
    if (path.length == 0) return;
    NSString *key = path.stringByStandardizingPath;
    NSMutableDictionary<NSString *, NSURL *> *active = ActiveBookmarks();
    @synchronized(active) {
        NSURL *url = active[key];
        if (url) {
            [url stopAccessingSecurityScopedResource];
            [active removeObjectForKey:key];
        }
    }
}

static void ReleaseAllSecurityScopedPaths(void) {
    NSMutableDictionary<NSString *, NSURL *> *active = ActiveBookmarks();
    @synchronized(active) {
        for (NSURL *url in active.allValues) {
            [url stopAccessingSecurityScopedResource];
        }
        [active removeAllObjects];
    }
}

/// Creates bookmark data for `url`. Tries security-scoped bookmark first so
/// sandboxed/App-Store-style builds keep access across launches; falls back to
/// a standard bookmark when running without App Sandbox entitlements (e.g.
/// ad-hoc local builds or unit tests).
static NSData *CreateBookmarkData(NSURL *url, BOOL *outSecurityScoped, NSError **error) {
    NSError *scopedError = nil;
    NSData *data = [url bookmarkDataWithOptions:NSURLBookmarkCreationWithSecurityScope
                 includingResourceValuesForKeys:nil
                                  relativeToURL:nil
                                          error:&scopedError];
    if (data) {
        if (outSecurityScoped) *outSecurityScoped = YES;
        return data;
    }
    NSError *plainError = nil;
    data = [url bookmarkDataWithOptions:0
         includingResourceValuesForKeys:nil
                          relativeToURL:nil
                                  error:&plainError];
    if (data) {
        if (outSecurityScoped) *outSecurityScoped = NO;
        return data;
    }
    if (error) {
        *error = plainError ?: scopedError;
    }
    return nil;
}

static NSDictionary *PickFolderOnMain(NSString *title, NSString *directory) {
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseFiles = NO;
    panel.canChooseDirectories = YES;
    panel.canCreateDirectories = YES;
    panel.allowsMultipleSelection = NO;
    if (title.length > 0) {
        panel.title = title;
    }
    if (directory.length > 0) {
        BOOL isDir = NO;
        if ([[NSFileManager defaultManager] fileExistsAtPath:directory isDirectory:&isDir] && isDir) {
            panel.directoryURL = [NSURL fileURLWithPath:directory isDirectory:YES];
        }
    }
    if ([panel runModal] != NSModalResponseOK || !panel.URL) {
        return @{@"cancelled": @YES};
    }
    NSURL *url = panel.URL;
    BOOL securityScoped = NO;
    NSError *error = nil;
    NSData *data = CreateBookmarkData(url, &securityScoped, &error);
    if (!data) {
        return @{
            @"error": error.localizedDescription ?: @"Could not create a folder bookmark.",
        };
    }
    RetainSecurityScopedAccess(url, securityScoped);
    return @{
        @"path": url.path ?: @"",
        @"bookmark": [data base64EncodedStringWithOptions:0],
        @"securityScoped": @(securityScoped),
    };
}

static NSDictionary *RunBookmarkOp(NSDictionary *input, NSError **error) {
    NSString *op = input[@"op"];
    if ([op isEqual:@"pick"]) {
        NSString *title = [input[@"title"] isKindOfClass:NSString.class] ? input[@"title"] : nil;
        NSString *directory =
            [input[@"directory"] isKindOfClass:NSString.class] ? input[@"directory"] : nil;
        __block NSDictionary *result = nil;
        if ([NSThread isMainThread]) {
            result = PickFolderOnMain(title, directory);
        } else {
            dispatch_sync(dispatch_get_main_queue(), ^{
                result = PickFolderOnMain(title, directory);
            });
        }
        if (result[@"error"]) {
            *error = BookmarkError(result[@"error"]);
            return nil;
        }
        return result;
    }

    if ([op isEqual:@"create"]) {
        NSString *path = [input[@"path"] isKindOfClass:NSString.class] ? input[@"path"] : nil;
        if (path.length == 0) {
            *error = BookmarkError(@"Folder path is required.");
            return nil;
        }
        NSURL *url = [NSURL fileURLWithPath:path isDirectory:YES];
        BOOL securityScoped = NO;
        NSData *data = CreateBookmarkData(url, &securityScoped, error);
        if (!data) {
            return nil;
        }
        RetainSecurityScopedAccess(url, securityScoped);
        return @{
            @"bookmark": [data base64EncodedStringWithOptions:0],
            @"securityScoped": @(securityScoped),
        };
    }

    if ([op isEqual:@"resolve"]) {
        NSString *encoded =
            [input[@"bookmark"] isKindOfClass:NSString.class] ? input[@"bookmark"] : nil;
        if (encoded.length == 0) {
            return @{@"error": @"Bookmark data is missing.", @"unavailable": @YES};
        }
        NSData *data = [[NSData alloc] initWithBase64EncodedString:encoded options:0];
        if (!data) {
            return @{@"error": @"Bookmark data could not be decoded.", @"unavailable": @YES};
        }
        BOOL securityScoped = [input[@"securityScoped"] boolValue];
        NSURLBookmarkResolutionOptions options =
            NSURLBookmarkResolutionWithoutUI | NSURLBookmarkResolutionWithoutMounting;
        if (securityScoped) {
            options |= NSURLBookmarkResolutionWithSecurityScope;
        }
        BOOL isStale = NO;
        NSError *resolveError = nil;
        NSURL *url = [NSURL URLByResolvingBookmarkData:data
                                               options:options
                                         relativeToURL:nil
                                   bookmarkDataIsStale:&isStale
                                                 error:&resolveError];
        if (!url) {
            return @{
                @"error": resolveError.localizedDescription
                    ?: @"Could not resolve the folder bookmark.",
                @"unavailable": @YES,
            };
        }
        if (securityScoped) {
            RetainSecurityScopedAccess(url, YES);
        }
        NSMutableDictionary *out = [NSMutableDictionary dictionaryWithDictionary:@{
            @"path": url.path ?: @"",
            @"stale": @(isStale),
            @"securityScoped": @(securityScoped),
        }];
        if (isStale) {
            NSURLBookmarkCreationOptions refreshOptions =
                securityScoped ? NSURLBookmarkCreationWithSecurityScope : 0;
            NSData *refreshed = [url bookmarkDataWithOptions:refreshOptions
                              includingResourceValuesForKeys:nil
                                               relativeToURL:nil
                                                       error:nil];
            if (refreshed) {
                out[@"refreshedBookmark"] = [refreshed base64EncodedStringWithOptions:0];
            }
        }
        return out;
    }

    if ([op isEqual:@"stop"]) {
        NSString *path = [input[@"path"] isKindOfClass:NSString.class] ? input[@"path"] : nil;
        ReleaseSecurityScopedPath(path);
        return @{};
    }

    if ([op isEqual:@"stop_all"]) {
        ReleaseAllSecurityScopedPaths();
        return @{};
    }

    *error = BookmarkError(@"Unknown bookmark operation.");
    return nil;
}

char *clipy_local_bookmark_op(const char *json) {
    @autoreleasepool {
        NSError *error = nil;
        NSData *raw = json ? [[NSString stringWithUTF8String:json] dataUsingEncoding:NSUTF8StringEncoding] : nil;
        NSDictionary *input = raw ? [NSJSONSerialization JSONObjectWithData:raw options:0 error:&error] : nil;
        NSDictionary *result = nil;
        @try {
            result = [input isKindOfClass:NSDictionary.class] ? RunBookmarkOp(input, &error) : nil;
        } @catch (NSException *exception) {
            error = BookmarkError(exception.reason ?: @"Bookmark operation failed.");
        }
        NSDictionary *payload = result ?: @{
            @"error": error.localizedDescription ?: @"Bookmark operation failed.",
        };
        NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        NSString *text = data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : nil;
        return strdup((text ?: @"{\"error\":\"Bookmark operation failed.\"}").UTF8String);
    }
}

void clipy_local_bookmark_free(char *value) {
    free(value);
}
