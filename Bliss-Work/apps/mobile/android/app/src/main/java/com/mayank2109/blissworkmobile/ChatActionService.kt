package com.mayank2109.blissworkmobile

import android.content.Intent
import com.facebook.react.HeadlessJsTaskService
import com.facebook.react.bridge.Arguments
import com.facebook.react.jstasks.HeadlessJsTaskConfig

/**
 * Runs the JS task `ChatNotificationAction` (src/chatnotif/chatActionTask.ts) for a notification
 * button, with no activity. If the app's JS runtime is already alive (app backgrounded) the task
 * runs inside it; if the process was closed, React Native boots the JS bundle in the background
 * first. Either way the request goes through the app's ApiClient, so token refresh and the
 * existing endpoints are reused as-is.
 *
 * The task result is reported back through ChatNotificationModule.reportActionResult.
 */
class ChatActionService : HeadlessJsTaskService() {
  override fun getTaskConfig(intent: Intent?): HeadlessJsTaskConfig? {
    val extras = intent?.extras ?: return null
    // The task also runs when the app is on screen (the user can answer a banner while in the app).
    return HeadlessJsTaskConfig("ChatNotificationAction", Arguments.fromBundle(extras), TASK_TIMEOUT_MS, true)
  }

  private companion object {
    // Longer than the ApiClient request timeout used by the task, shorter than the reply watchdog.
    const val TASK_TIMEOUT_MS = 45_000L
  }
}
