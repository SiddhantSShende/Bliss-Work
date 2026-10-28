#import <React/RCTBridgeModule.h>
#import <AudioToolbox/AudioToolbox.h>

/**
 * iOS side of src/calls/incomingCallNative.ts — FOREGROUND RING ONLY.
 *
 * Android's IncomingCall module also posts a call-style full-screen
 * notification; iOS has no counterpart here (that would be CallKit, which needs
 * a server-sent VoIP push the backend does not send). So only the two ring
 * methods exist, and the JS side never calls anything else on iOS: a
 * backgrounded iOS app gets the expo-notifications ring instead.
 *
 * While BlissWork is open the in-app ring screen is the UI and JS deliberately
 * posts no notification, so this is the only sound. It uses a system sound on a
 * timer plus vibration, which follows the ringer switch/volume like any other
 * foreground alert.
 */
@interface IncomingCall : NSObject <RCTBridgeModule>
@end

@implementation IncomingCall {
  NSTimer *_timer;
}

RCT_EXPORT_MODULE()

+ (BOOL)requiresMainQueueSetup { return YES; }

- (dispatch_queue_t)methodQueue { return dispatch_get_main_queue(); }

static const SystemSoundID kRingSound = 1005;  // system "Alarm" tone
static const NSTimeInterval kRingInterval = 2.5;

- (void)ring {
  AudioServicesPlayAlertSound(kRingSound);
  AudioServicesPlaySystemSound(kSystemSoundID_Vibrate);
}

RCT_EXPORT_METHOD(startRingtone) {
  if (_timer) return;
  [self ring];
  _timer = [NSTimer scheduledTimerWithTimeInterval:kRingInterval target:self selector:@selector(ring) userInfo:nil repeats:YES];
}

RCT_EXPORT_METHOD(stopRingtone) {
  [_timer invalidate];
  _timer = nil;
}

- (void)invalidate {
  [_timer invalidate];
  _timer = nil;
}

@end
