// Finder does not always offer Open With for folders. Expose the same
// document handoff through its Services menu, including mixed selections.
#import <AppKit/AppKit.h>

@interface KawooshServices : NSObject
@end

@implementation KawooshServices
- (void)openInKawoosh:(NSPasteboard *)board userData:(NSString *)data error:(NSString **)error {
    NSArray<NSURL *> *urls = [board readObjectsForClasses:@[NSURL.class]
        options:@{NSPasteboardURLReadingFileURLsOnlyKey: @YES}];
    id<NSApplicationDelegate> delegate = NSApp.delegate;
    if (!urls.count || ![delegate respondsToSelector:@selector(application:openURLs:)]) {
        if (error) *error = @"Kawoosh could not open the selection.";
        return;
    }

    // kui queues these for the first window even during a cold launch.
    [delegate application:NSApp openURLs:urls];
    [NSApp activateIgnoringOtherApps:YES];
}
@end

void kawoosh_install_services(void) {
    @autoreleasepool {
        NSApplication.sharedApplication.servicesProvider = [KawooshServices new];
    }
}
