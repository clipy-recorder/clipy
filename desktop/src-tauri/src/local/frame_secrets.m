// Secrets in a take's frames (Settings → "Black out secrets in frames", on by
// default): the text in one extracted JPEG, read with Vision on this Mac, and
// the boxes Rust chose blacked out in that same file. The rules for what is a
// secret are in the `clipy-local-redact` crate; this file only reads text and
// draws boxes. Nothing leaves the Mac and no model is downloaded.
//
// Text recognition works the way `transcription_dictionary/screen_names.m`
// does it (VNRecognizeTextRequest, accurate, no language correction, so a key
// is not "corrected" into words). Boxes are returned normalised with the
// origin at the top left, for the line and for each whitespace-separated
// token, with token offsets in UTF-16 units as NSString counts them.
//
// Called from the local processing thread, never the main thread.

#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#import <Vision/Vision.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *Json(NSDictionary *object) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:object options:0 error:nil];
    NSString *text = data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : nil;
    return strdup(text.UTF8String ?: "{\"error\":\"encode\"}");
}

// Reasons are fixed words, never frame content, so the caller may log them
// and the AREC may print them.
static char *Fail(NSString *reason) { return Json(@{@"error": reason}); }

// Vision's normalised rect (origin bottom left) as {x,y,width,height} with
// the origin at the top left.
static NSDictionary *TopLeft(CGRect box) {
    return @{@"x": @(box.origin.x), @"y": @(1.0 - box.origin.y - box.size.height),
             @"width": @(box.size.width), @"height": @(box.size.height)};
}

static NSArray<NSDictionary *> *Tokens(VNRecognizedText *text) {
    NSMutableArray<NSDictionary *> *tokens = [NSMutableArray array];
    NSString *string = text.string;
    NSCharacterSet *space = [NSCharacterSet whitespaceAndNewlineCharacterSet];
    NSUInteger length = string.length;
    NSUInteger at = 0;
    while (at < length) {
        while (at < length && [space characterIsMember:[string characterAtIndex:at]]) at++;
        if (at >= length) break;
        NSUInteger start = at;
        while (at < length && ![space characterIsMember:[string characterAtIndex:at]]) at++;
        NSRange range = NSMakeRange(start, at - start);
        NSError *error = nil;
        VNRectangleObservation *box = [text boundingBoxForRange:range error:&error];
        // No box for this token: Rust falls back to the whole line.
        if (!box) continue;
        [tokens addObject:@{@"start": @(start), @"end": @(at), @"box": TopLeft(box.boundingBox)}];
    }
    return tokens;
}

// Returns an owned JSON string, never NULL: {"lines":[{"text","box",
// "tokens":[{"start","end","box"}]}],"ms":N} in reading order, or
// {"error":"<reason>"}. Blocks for at most about `timeout_seconds`.
char *clipy_frame_text(const char *path, double timeout_seconds) {
    @autoreleasepool {
        if (!path) return Fail(@"path");
        CFAbsoluteTime started = CFAbsoluteTimeGetCurrent();
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
        VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
        request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        request.usesLanguageCorrection = NO;
        if (@available(macOS 13.0, *)) request.automaticallyDetectsLanguage = YES;
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithURL:url options:@{}];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block BOOL ok = NO;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool {
                ok = [handler performRequests:@[request] error:nil];
            }
            dispatch_semaphore_signal(done);
        });
        double wait = timeout_seconds > 0.05 ? timeout_seconds : 0.05;
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(wait * NSEC_PER_SEC))) != 0) {
            [request cancel];
            return Fail(@"timeout");
        }
        if (!ok) return Fail(@"recognize");
        NSMutableArray<NSDictionary *> *lines = [NSMutableArray array];
        for (VNRecognizedTextObservation *observation in request.results) {
            VNRecognizedText *best = [observation topCandidates:1].firstObject;
            if (!best.string.length) continue;
            [lines addObject:@{@"text": best.string, @"box": TopLeft(observation.boundingBox),
                               @"tokens": Tokens(best)}];
        }
        // Reading order, top to bottom then left to right, so a private key's
        // body lines follow its BEGIN line.
        [lines sortUsingComparator:^NSComparisonResult(NSDictionary *a, NSDictionary *b) {
            double ay = [a[@"box"][@"y"] doubleValue], by = [b[@"box"][@"y"] doubleValue];
            double ah = [a[@"box"][@"height"] doubleValue];
            if (fabs(ay - by) > ah / 2) return ay < by ? NSOrderedAscending : NSOrderedDescending;
            double ax = [a[@"box"][@"x"] doubleValue], bx = [b[@"box"][@"x"] doubleValue];
            return ax < bx ? NSOrderedAscending : (ax > bx ? NSOrderedDescending : NSOrderedSame);
        }];
        int ms = (int)((CFAbsoluteTimeGetCurrent() - started) * 1000);
        return Json(@{@"lines": lines, @"ms": @(ms)});
    }
}

// Fills each of `regions_json` ([{"x","y","width","height"}], normalised, top
// left origin) with solid black in the JPEG at `path`, and replaces the file
// atomically: the unredacted pixels are never left in a second file. Returns
// an owned JSON string, never NULL: {"regions":N} or {"error":"<reason>"}.
char *clipy_frame_blackout(const char *path, const char *regions_json) {
    @autoreleasepool {
        if (!path || !regions_json) return Fail(@"input");
        NSString *file = [NSString stringWithUTF8String:path];
        NSData *json = [[NSString stringWithUTF8String:regions_json] dataUsingEncoding:NSUTF8StringEncoding];
        NSArray *regions = json ? [NSJSONSerialization JSONObjectWithData:json options:0 error:nil] : nil;
        if (![regions isKindOfClass:NSArray.class]) return Fail(@"input");
        if (regions.count == 0) return Json(@{@"regions": @0});

        CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)[NSURL fileURLWithPath:file], NULL);
        if (!source) return Fail(@"read");
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
        CFRelease(source);
        if (!image) return Fail(@"decode");
        size_t width = CGImageGetWidth(image), height = CGImageGetHeight(image);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef context = CGBitmapContextCreate(NULL, width, height, 8, 0, space,
                                                     kCGImageAlphaNoneSkipLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (!context) { CGImageRelease(image); return Fail(@"context"); }
        CGContextDrawImage(context, CGRectMake(0, 0, width, height), image);
        CGImageRelease(image);
        CGContextSetRGBFillColor(context, 0, 0, 0, 1);
        NSUInteger drawn = 0;
        for (NSDictionary *region in regions) {
            if (![region isKindOfClass:NSDictionary.class]) continue;
            double x = [region[@"x"] doubleValue], y = [region[@"y"] doubleValue];
            double w = [region[@"width"] doubleValue], h = [region[@"height"] doubleValue];
            if (!isfinite(x) || !isfinite(y) || !isfinite(w) || !isfinite(h) || w <= 0 || h <= 0) continue;
            // Bitmap contexts put the origin at the bottom left. Round outwards
            // so a box never stops a pixel short of a glyph.
            CGRect box = CGRectMake(floor(x * width), floor((1.0 - y - h) * height),
                                    ceil(w * width) + 1, ceil(h * height) + 1);
            CGContextFillRect(context, CGRectIntersection(box, CGRectMake(0, 0, width, height)));
            drawn++;
        }
        CGImageRef redacted = CGBitmapContextCreateImage(context);
        CGContextRelease(context);
        if (!redacted) return Fail(@"draw");

        NSString *temp = [file stringByAppendingString:@".redact.tmp"];
        CGImageDestinationRef dest = CGImageDestinationCreateWithURL((__bridge CFURLRef)[NSURL fileURLWithPath:temp],
                                                                     CFSTR("public.jpeg"), 1, NULL);
        BOOL ok = NO;
        if (dest) {
            CGImageDestinationAddImage(dest, redacted, (__bridge CFDictionaryRef)@{
                (__bridge id)kCGImageDestinationLossyCompressionQuality: @0.85});
            ok = CGImageDestinationFinalize(dest);
            CFRelease(dest);
        }
        CGImageRelease(redacted);
        if (!ok || rename(temp.fileSystemRepresentation, file.fileSystemRepresentation) != 0) {
            [[NSFileManager defaultManager] removeItemAtPath:temp error:nil];
            return Fail(@"write");
        }
        return Json(@{@"regions": @(drawn)});
    }
}

void clipy_frame_secrets_free(char *value) { free(value); }
