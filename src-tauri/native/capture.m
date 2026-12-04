#import <AppKit/AppKit.h>
#import <Vision/Vision.h>
#import <Carbon/Carbon.h>
#import <ImageIO/ImageIO.h>
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

char *dl_recognize_text(const unsigned char *bytes, size_t length) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:bytes length:length];
        VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
        request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        NSArray<NSString *> *languages =
            [VNRecognizeTextRequest supportedRecognitionLanguagesForTextRecognitionLevel:request.recognitionLevel
                revision:request.revision error:nil];
        NSMutableArray<NSString *> *selected = [NSMutableArray array];
        for (NSString *language in @[@"zh-Hans", @"zh-Hant", @"en-US"]) {
            if ([languages containsObject:language]) [selected addObject:language];
        }
        if (selected.count > 0) request.recognitionLanguages = selected;
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithData:data options:@{}];
        if (![handler performRequests:@[request] error:nil]) return NULL;
        NSMutableArray<NSString *> *lines = [NSMutableArray array];
        for (VNRecognizedTextObservation *observation in request.results) {
            VNRecognizedText *match = [[observation topCandidates:1] firstObject];
            if (match.string) [lines addObject:match.string];
        }
        return strdup([[lines componentsJoinedByString:@"\n"] UTF8String]);
    }
}

void dl_free_text(char *text) { free(text); }

bool dl_copy_image(const unsigned char *bytes, size_t length) {
    @autoreleasepool {
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        return [board setData:[NSData dataWithBytes:bytes length:length] forType:NSPasteboardTypePNG];
    }
}

bool dl_copy_text(const unsigned char *bytes, size_t length) {
    @autoreleasepool {
        NSString *text = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
        if (!text) return false;
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        return [board setString:text forType:NSPasteboardTypeString];
    }
}

static void (*hotkey_callback)(void);

static OSStatus handle_hotkey(EventHandlerCallRef next, EventRef event, void *context) {
    (void)next;
    (void)context;
    EventHotKeyID key;
    OSStatus status = GetEventParameter(event, kEventParamDirectObject, typeEventHotKeyID,
                                       NULL, sizeof(key), NULL, &key);
    if (status != noErr || key.signature != 0x444c534e || key.id != 1 || !hotkey_callback) {
        return eventNotHandledErr;
    }
    hotkey_callback();
    return noErr;
}

bool dl_register_capture_hotkey(void (*callback)(void)) {
    static EventHotKeyRef key_ref;
    static EventHandlerRef handler_ref;
    if (key_ref) return true;
    EventTypeSpec type = { kEventClassKeyboard, kEventHotKeyPressed };
    if (InstallEventHandler(GetApplicationEventTarget(), handle_hotkey, 1, &type, NULL, &handler_ref) != noErr) {
        return false;
    }
    EventHotKeyID id = { 0x444c534e, 1 };
    if (RegisterEventHotKey(kVK_ANSI_X, cmdKey | shiftKey, id, GetApplicationEventTarget(), 0, &key_ref) != noErr) {
        RemoveEventHandler(handler_ref);
        return false;
    }
    hotkey_callback = callback;
    return true;
}


void dl_capture_screen_size(uint32_t *width, uint32_t *height) {
    CGRect bounds = CGDisplayBounds(CGMainDisplayID());
    *width = (uint32_t)bounds.size.width;
    *height = (uint32_t)bounds.size.height;
}


void dl_prepare_capture_overlay(void *native_window) {
    NSWindow *window = (__bridge NSWindow *)native_window;
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                                NSWindowCollectionBehaviorFullScreenAuxiliary;
    window.level = CGWindowLevelForKey(kCGScreenSaverWindowLevelKey);
    window.opaque = YES;
    window.hasShadow = NO;
}


bool dl_write_display_png(const char *path) {
    @autoreleasepool {
        // Older SDKs have no declaration for the authorization query.
        bool (*preflight)(void) = dlsym(RTLD_DEFAULT, "CGPreflightScreenCaptureAccess");
        if (preflight && !preflight()) return false;

        // Read the compositor before the editor or selection overlay can change focus.
        CGImageRef snapshot = CGDisplayCreateImage(CGMainDisplayID());
        if (!snapshot) return false;
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        CGImageDestinationRef output = CGImageDestinationCreateWithURL(
            (__bridge CFURLRef)url, CFSTR("public.png"), 1, NULL
        );
        if (!output) {
            CGImageRelease(snapshot);
            return false;
        }
        CGImageDestinationAddImage(output, snapshot, NULL);
        const bool written = CGImageDestinationFinalize(output);
        CFRelease(output);
        CGImageRelease(snapshot);
        return written;
    }
}
