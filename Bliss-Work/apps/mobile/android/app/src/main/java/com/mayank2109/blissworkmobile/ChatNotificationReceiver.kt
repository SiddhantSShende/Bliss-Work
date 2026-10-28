package com.mayank2109.blissworkmobile

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * The Reply / Mark as read buttons on a chat notification. Not exported: only the
 * PendingIntents ChatNotifications builds can reach it. Runs with the app in any state — the
 * work (posting the reply, telling the backend) is handed to [ChatActionService] so it uses the
 * app's own signed-in session instead of opening an activity.
 */
class ChatNotificationReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    when (intent.action) {
      ChatNotifications.ACTION_REPLY -> ChatNotifications.handleReply(context, intent)
      ChatNotifications.ACTION_MARK_READ -> ChatNotifications.handleMarkRead(context, intent)
    }
  }
}
