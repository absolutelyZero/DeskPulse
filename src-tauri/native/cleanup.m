#import <AppKit/AppKit.h>
#include <string.h>

char *dl_running_bundle_ids(void) {
    @autoreleasepool {
        NSMutableArray<NSString *> *identifiers = [NSMutableArray array];
        for (NSRunningApplication *application in NSWorkspace.sharedWorkspace.runningApplications) {
            NSString *identifier = application.bundleIdentifier;
            if (identifier.length > 0 && !application.terminated) {
                [identifiers addObject:identifier];
            }
        }
        return strdup([identifiers componentsJoinedByString:@"\n"].UTF8String);
    }
}
