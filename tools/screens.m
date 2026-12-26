// 在 Mac 上多接一块假的屏幕（系统自带、没公开的 CGVirtualDisplay），试两块屏幕用。只在 GitHub 的机器上用：接上以后别的窗口会跟着挪。
// 编：clang -fobjc-arc -framework Cocoa tools/screens.m -o screens
// 用法：screens list（每块一行：左,上,宽,高 放大几倍 编号）/ screens add 宽,高,1或2（接上，一直到这个程序退出）/ screens at 编号 左,上（摆到哪）
#import <Cocoa/Cocoa.h>

@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned)w height:(unsigned)h refreshRate:(double)r;
@end
@interface CGVirtualDisplaySettings : NSObject
@property unsigned hiDPI;
@property(strong) NSArray *modes;
@end
@interface CGVirtualDisplayDescriptor : NSObject
@property(strong) dispatch_queue_t queue;
@property(strong) NSString *name;
@property unsigned maxPixelsWide, maxPixelsHigh, productID, vendorID, serialNum;
@property CGSize sizeInMillimeters;
@end
@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)d;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)s;
@property(readonly) unsigned displayID;
@end

static void list(void) {
    CGDirectDisplayID ids[8];
    uint32_t n = 0;
    CGGetActiveDisplayList(8, ids, &n);
    for (uint32_t i = 0; i < n; i++) {
        CGRect r = CGDisplayBounds(ids[i]);
        CGDisplayModeRef m = CGDisplayCopyDisplayMode(ids[i]);
        double s = m ? (double)CGDisplayModeGetPixelWidth(m) / CGDisplayModeGetWidth(m) : 1;
        printf("%.0f,%.0f,%.0f,%.0f %g %u\n", r.origin.x, r.origin.y, r.size.width, r.size.height, s, ids[i]);
    }
}

int main(int argc, char **argv) {
    @autoreleasepool {
        NSString *what = argc > 1 ? @(argv[1]) : @"list";
        if ([what isEqual:@"list"]) return list(), 0;
        if ([what isEqual:@"at"] && argc > 3) {
            int x = 0, y = 0;
            sscanf(argv[3], "%d,%d", &x, &y);
            CGDisplayConfigRef c;
            CGBeginDisplayConfiguration(&c);
            CGConfigureDisplayOrigin(c, (CGDirectDisplayID)atoi(argv[2]), x, y);
            printf("摆好：%d\n", CGCompleteDisplayConfiguration(c, kCGConfigureForSession));
            return list(), 0;
        }
        unsigned w = 1440, h = 900, s = 2;
        if (![what isEqual:@"add"] || argc < 3 || sscanf(argv[2], "%u,%u,%u", &w, &h, &s) != 3) return puts("screens list | add 宽,高,倍 | at 编号 左,上"), 1;
        CGVirtualDisplayDescriptor *d = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
        d.queue = dispatch_get_main_queue();
        d.name = @"look";
        d.maxPixelsWide = w * s;
        d.maxPixelsHigh = h * s;
        d.sizeInMillimeters = CGSizeMake(w * 0.2, h * 0.2);
        d.productID = 0x1234, d.vendorID = 0x3456, d.serialNum = 1;
        CGVirtualDisplay *v = [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:d];
        CGVirtualDisplaySettings *set = [NSClassFromString(@"CGVirtualDisplaySettings") new];
        set.hiDPI = s > 1;
        set.modes = @[ [[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:w height:h refreshRate:60] ];
        printf("接上 %d，编号 %u\n", [v applySettings:set], v.displayID);
        fflush(stdout);
        [NSRunLoop.mainRunLoop run];
        (void)v;
    }
}
