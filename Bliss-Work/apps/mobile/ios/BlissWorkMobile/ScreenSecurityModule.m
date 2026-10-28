#import <React/RCTBridgeModule.h>
#import <React/RCTEventEmitter.h>
#import <UIKit/UIKit.h>

/**
 * iOS side of src/security/screenSecurity.ts (Android: ScreenSecurityModule.kt).
 *
 * DETECTION ONLY. iOS has no public API that blocks screenshots or screen
 * recording of an app's own window (Android's FLAG_SECURE has no equivalent),
 * so `setProtected` is deliberately a no-op here — it does not pretend to block
 * anything. What iOS does provide is UIApplicationUserDidTakeScreenshotNotification,
 * posted AFTER the screenshot has been taken; that is forwarded to JS as
 * `screenshotAttempt`, which reports it into the open chat/channel exactly as
 * the Android callback does.
 */
@interface ScreenSecurity : RCTEventEmitter <RCTBridgeModule>
@end

@implementation ScreenSecurity {
  BOOL _observing;
}

RCT_EXPORT_MODULE()

+ (BOOL)requiresMainQueueSetup { return NO; }

- (NSArray<NSString *> *)supportedEvents { return @[ @"screenshotAttempt" ]; }

- (void)startObserving {
  if (_observing) return;
  _observing = YES;
  [[NSNotificationCenter defaultCenter] addObserver:self
                                           selector:@selector(onScreenshot)
                                               name:UIApplicationUserDidTakeScreenshotNotification
                                             object:nil];
}

- (void)stopObserving {
  if (!_observing) return;
  _observing = NO;
  [[NSNotificationCenter defaultCenter] removeObserver:self
                                                  name:UIApplicationUserDidTakeScreenshotNotification
                                                object:nil];
}

- (void)onScreenshot {
  [self sendEventWithName:@"screenshotAttempt" body:nil];
}

- (void)invalidate {
  [self stopObserving];
  [super invalidate];
}

// iOS cannot block capture; kept so the shared JS contract is satisfied.
RCT_EXPORT_METHOD(setProtected : (BOOL)on) {}

RCT_EXPORT_METHOD(isDetectionSupported : (RCTPromiseResolveBlock)resolve reject : (RCTPromiseRejectBlock)reject) {
  resolve(@YES);
}

@end
