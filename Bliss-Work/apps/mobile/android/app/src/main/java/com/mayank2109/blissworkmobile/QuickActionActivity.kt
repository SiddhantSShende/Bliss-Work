package com.mayank2109.blissworkmobile

import android.content.Intent
import android.os.Bundle
import android.view.WindowManager

import com.facebook.react.ReactActivity
import com.facebook.react.ReactActivityDelegate
import com.facebook.react.defaults.DefaultNewArchitectureEntryPoint.fabricEnabled
import com.facebook.react.defaults.DefaultReactActivityDelegate

import expo.modules.ReactActivityDelegateWrapper

/**
 * Launcher quick action (long-press the app icon -> "Quick Access"): the card with the Chats / Channel / Task tabs.
 *
 * A dedicated, dialog-style Activity that hosts ONLY the small `quick` React root
 * (see src/quick/QuickRoot.tsx). It is deliberately NOT part of MainActivity's task:
 *
 *  - `taskAffinity` differs from the app's, so the launcher's NEW_TASK launch makes a
 *    separate task instead of resuming (or creating) the normal BlissWork task. The
 *    normal app's navigation stack is never touched and never created.
 *  - `excludeFromRecents` keeps that task out of Android Recent Apps.
 *  - The shortcut targets this class directly (res/xml/shortcuts.xml), so MainActivity
 *    is not launched at all.
 *
 * It reuses the app's own JS session + API client (one refresh-token owner, so token
 * rotation can never be raced by a second HTTP stack) — no separate backend or auth.
 *
 * The task is torn down with finishAndRemoveTask() when the flow ends (QuickActionTaskModule,
 * called from JS), and the Activity also ends when the user leaves it (Home / Recents) so no
 * half-finished quick-action task lingers invisibly behind the launcher. Every shortcut tap
 * starts a fresh instance (launchMode standard), so there is no stale mode to re-deliver.
 */
class QuickActionActivity : ReactActivity() {
  private var quickMode: String = MODE_CHAT

  override fun onCreate(savedInstanceState: Bundle?) {
    setTheme(R.style.Theme_App_QuickAction)
    // Same screenshot / screen-recording protection as MainActivity: this window shows
    // member names, channel names and message drafts.
    window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    quickMode = modeFrom(intent)
    // null: never restore JS state from a previous (possibly other-mode) instance.
    super.onCreate(null)
  }

  /**
   * Home / Recents / another app took the screen: the quick action is over. Rotation and
   * other configuration changes are excluded (and handled by configChanges in the manifest).
   */
  override fun onStop() {
    super.onStop()
    if (!isFinishing && !isChangingConfigurations) finish()
  }

  override fun getMainComponentName(): String = "quick"

  override fun createReactActivityDelegate(): ReactActivityDelegate {
    return ReactActivityDelegateWrapper(
      this,
      BuildConfig.IS_NEW_ARCHITECTURE_ENABLED,
      object : DefaultReactActivityDelegate(this, mainComponentName, fabricEnabled) {
        override fun getLaunchOptions(): Bundle = Bundle().apply { putString("mode", quickMode) }
      }
    )
  }

  companion object {
    const val EXTRA_MODE = "com.mayank2109.blissworkmobile.QUICK_MODE"
    const val MODE_CHAT = "chat"
    const val MODE_CHANNEL = "channel"
    const val MODE_TASK = "task"

    /** Only the three known modes are accepted; anything else (or no extra) is Chats. */
    fun modeFrom(intent: Intent?): String =
      when (val m = intent?.getStringExtra(EXTRA_MODE)) {
        MODE_CHAT, MODE_CHANNEL, MODE_TASK -> m
        else -> MODE_CHAT
      }
  }
}
