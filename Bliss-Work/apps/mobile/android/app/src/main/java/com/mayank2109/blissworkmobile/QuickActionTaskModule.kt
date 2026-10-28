package com.mayank2109.blissworkmobile

import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod

/**
 * Ends the current task outright (finishAndRemoveTask), so nothing is left behind in Android
 * Recents.
 *
 * Called from JS (src/quick/QuickRoot.tsx) when a launcher quick action — Chats / Channels /
 * Task, res/xml/shortcuts.xml — is finished. Those run in QuickActionActivity, which has its own
 * task (own taskAffinity) and is excludeFromRecents, so removing "the current task" can only ever
 * remove that quick-action task, never the normal app's. Plain finish() would also work for
 * the activity, but finishAndRemoveTask() guarantees the task record goes with it.
 */
class QuickActionTaskModule(private val ctx: ReactApplicationContext) : ReactContextBaseJavaModule(ctx) {
  override fun getName(): String = "QuickActionTask"

  @ReactMethod
  fun finishAndRemoveTask(promise: Promise) {
    val activity = ctx.currentActivity
    if (activity == null) {
      promise.resolve(false)
      return
    }
    activity.runOnUiThread {
      try {
        promise.resolve(activity.finishAndRemoveTask())
      } catch (e: Exception) {
        promise.resolve(false)
      }
    }
  }
}
