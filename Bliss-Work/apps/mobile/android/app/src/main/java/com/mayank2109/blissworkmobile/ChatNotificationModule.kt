package com.mayank2109.blissworkmobile

import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod
import com.facebook.react.bridge.ReadableMap
import com.facebook.react.modules.core.DeviceEventManagerModule
import java.lang.ref.WeakReference

/**
 * JS bridge for [ChatNotifications] (src/chatnotif/chatNotificationNative.ts).
 *
 *  - [show]/[cancelThread]: post and clear a conversation's notification.
 *  - [reportActionResult]: the headless task tells native whether a reply went through.
 *  - [getStatus]/[openSettings]: let the app explain (never override) a switched-off or
 *    de-prioritised channel — Android leaves that choice to the user.
 *  - Taps: [MainActivity] calls [onActivityIntent]; the target is emitted as `chatNotificationTap`
 *    or held for [consumeLaunchTap] when the app was started by the tap.
 */
class ChatNotificationModule(private val ctx: ReactApplicationContext) : ReactContextBaseJavaModule(ctx) {

  init {
    instance = WeakReference(this)
  }

  override fun getName(): String = "ChatNotification"

  @ReactMethod
  fun show(args: ReadableMap, promise: Promise) {
    try {
      val kind = args.getString("kind") ?: return promise.resolve(false)
      val threadId = args.getString("threadId") ?: return promise.resolve(false)
      val thread = ChatNotifications.ChatThread(
        kind = kind,
        id = threadId,
        peerId = args.getString("peerId").orEmpty(),
        peerName = args.getString("peerName").orEmpty(),
        channelName = args.getString("channelName").orEmpty(),
      )
      val posted = ChatNotifications.post(
        ctx,
        thread,
        ChatNotifications.Incoming(
          messageId = args.getString("messageId") ?: "$threadId:${System.nanoTime()}",
          seq = if (args.hasKey("seq") && !args.isNull("seq")) args.getDouble("seq").toLong() else 0L,
          senderId = args.getString("senderId").orEmpty(),
          senderName = args.getString("senderName").orEmpty().ifBlank { "Someone" },
          text = args.getString("text").orEmpty(),
          timeMs = if (args.hasKey("timeMs") && !args.isNull("timeMs")) args.getDouble("timeMs").toLong() else System.currentTimeMillis(),
        ),
      )
      promise.resolve(posted)
    } catch (e: Exception) {
      // The exception class only — its message could quote the notification text.
      promise.reject("E_CHAT_NOTIFICATION", e.javaClass.simpleName)
    }
  }

  @ReactMethod
  fun cancelThread(kind: String, threadId: String) = ChatNotifications.cancel(ctx, kind, threadId)

  @ReactMethod
  fun reportActionResult(args: ReadableMap) {
    val clientId = args.getString("clientId") ?: return
    ChatNotifications.finishReply(ctx, clientId, args.getBoolean("ok"), args.getString("reason").orEmpty())
  }

  /** What the user's settings currently allow; `headsUp` is true only if a banner can appear. */
  @ReactMethod
  fun getStatus(promise: Promise) {
    ChatNotifications.ensureChannel(ctx)
    val enabled = androidx.core.app.NotificationManagerCompat.from(ctx).areNotificationsEnabled()
    val importance = ChatNotifications.channelImportance(ctx)
    promise.resolve(Arguments.createMap().apply {
      putBoolean("notificationsEnabled", enabled)
      putInt("channelImportance", importance)
      putBoolean("headsUp", enabled && (importance == -1 || importance >= NotificationManager.IMPORTANCE_HIGH))
    })
  }

  /** The system page for the chat channel (or the app's page before Android 8). */
  @ReactMethod
  fun openSettings() {
    val i = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
        .putExtra(Settings.EXTRA_APP_PACKAGE, ctx.packageName)
        .putExtra(Settings.EXTRA_CHANNEL_ID, ChatNotifications.CHANNEL_ID)
    } else {
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${ctx.packageName}"))
    }
    i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    try {
      ctx.startActivity(i)
    } catch (_: Exception) {
      // No settings screen to open on this device.
    }
  }

  @ReactMethod
  fun consumeLaunchTap(promise: Promise) {
    val p = pending
    pending = null
    promise.resolve(p?.let { toMap(it) })
  }

  @ReactMethod
  fun addListener(eventName: String) {}

  @ReactMethod
  fun removeListeners(count: Double) {}

  companion object {
    private class Tap(val kind: String, val threadId: String, val peerId: String, val peerName: String, val channelName: String)

    @Volatile private var pending: Tap? = null
    private var instance: WeakReference<ChatNotificationModule>? = null

    private fun toMap(t: Tap) = Arguments.createMap().apply {
      putString("kind", t.kind)
      putString("threadId", t.threadId)
      putString("peerId", t.peerId)
      putString("peerName", t.peerName)
      putString("channelName", t.channelName)
    }

    /** From MainActivity.onCreate / onNewIntent: a chat notification was tapped. */
    @JvmStatic
    fun onActivityIntent(activity: Activity, intent: Intent?) {
      if (intent == null || !intent.getBooleanExtra(ChatNotifications.EXTRA_OPEN, false)) return
      val thread = ChatNotifications.threadFrom(intent) ?: return
      // Handle each tap once: the same intent is redelivered on activity recreation.
      intent.removeExtra(ChatNotifications.EXTRA_OPEN)
      // MainActivity is exported: only a tap on a notification this app posted (it carries the token) may navigate.
      if (!IntentTrust.verify(activity, intent.getStringExtra(IntentTrust.EXTRA_TOKEN), "chat", thread.kind, thread.id)) return
      val tap = Tap(thread.kind, thread.id, thread.peerId, thread.peerName, thread.channelName)
      val m = instance?.get()
      if (m != null && m.ctx.hasActiveReactInstance()) {
        m.ctx.getJSModule(DeviceEventManagerModule.RCTDeviceEventEmitter::class.java).emit("chatNotificationTap", toMap(tap))
        pending = null
      } else {
        pending = tap
      }
    }
  }
}
