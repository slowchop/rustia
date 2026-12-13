#import <UIKit/UIKit.h>
#import <stdlib.h>

extern int rustia_test_main(int argc, char **argv);

static int test_argc;
static char **test_argv;

@interface RustiaTestHostDelegate : UIResponder <UIApplicationDelegate>
@property(strong, nonatomic) UIWindow *window;
@end

@implementation RustiaTestHostDelegate
- (BOOL)application:(UIApplication *)application didFinishLaunchingWithOptions:(NSDictionary *)options {
    self.window = [[UIWindow alloc] initWithFrame:[UIScreen mainScreen].bounds];
    self.window.rootViewController = [[UIViewController alloc] init];
    self.window.rootViewController.view.backgroundColor = [UIColor whiteColor];
    [self.window makeKeyAndVisible];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC),
                   dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        int status = rustia_test_main(test_argc, test_argv);
        exit(status);
    });
    return YES;
}
@end

int rustia_ios_host_main(int argc, char **argv) {
    test_argc = argc;
    test_argv = argv;
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass([RustiaTestHostDelegate class]));
    }
}
