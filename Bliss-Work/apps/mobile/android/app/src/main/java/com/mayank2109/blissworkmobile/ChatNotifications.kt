package com.mayank2109.blissworkmobile

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import androidx.core.graphics.drawable.IconCompat
import com.facebook.react.HeadlessJsTaskService
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Chat-message notifications for Android: the part that has to be native.
 *
 * Why this is not expo-notifications any more: expo's builder produces a plain BigText
 * notification (title = app name, no Person, no CATEGORY_MESSAGE, no RemoteInput), and every post
 * goes through a JS round trip (the foreground handler) that is throttled while the app is in the
 * background. A real chat notification needs [NotificationCompat.MessagingStyle] (sender name +
 * message as the heads-up title/text, history per conversation), the MESSAGE category, and inline
 * reply via [RemoteInput] — none of which expo-notifications exposes.
 *
 * What lives here (no React context needed, so the receiver can use it with the app closed):
 *  - [ensureChannel]: the HIGH-importance `chat-messages-v2` channel. Heads-up requires channel
 *    importance HIGH; Android freezes a channel's importance after creation, which is why this is
 *    a NEW id rather than a redefinition of the old `messages` channel (see [CHANNEL_ID]).
 *  - [post]: one notification per conversation, messages appended (MessagingStyle), de-duplicated
 *    by message id.
 *  - [handleReply] / [handleMarkRead]: the notification action buttons. They do not open the app.
 *    The network call is made by the app's own JS (ApiClient + session refresh) through
 *    [ChatActionService] -> headless task `ChatNotificationAction`, and reports back through
 *    [finishReply].
 *
 * Privacy: message text is only ever handed to the notification and the headless task; it is never
 * logged.
 */
object ChatNotifications {
  private const val LOG = "blisswork.chat_notif"

  /** Notification tag, so these ids can never collide with another notifier's. */
  const val TAG = "blisswork.chat"

  /**
   * A new channel id on purpose. Android never changes the importance (or sound/vibration) of an
   * existing channel — not on re-create, not on delete + re-create (the system restores the old
   * settings). The old `messages` channel was created by expo-notifications and, on a phone where
   * it ever ended up below HIGH or got changed, can only be fixed by a new id. See pushChannels.ts
   * for the same lesson with `tasks` -> `tasks-v2`. `messages` itself stays: server pushes (FCM)
   * name it.
   */
  const val CHANNEL_ID = "chat-messages-v2"

  const val KIND_CHAT = "chat"
  const val KIND_CHANNEL = "channel"

  const val KEY_TEXT_REPLY = "blisswork.chat.reply_text"

  const val ACTION_REPLY = "com.mayank2109.blissworkmobile.CHAT_REPLY"
  const val ACTION_MARK_READ = "com.mayank2109.blissworkmobile.CHAT_MARK_READ"

  const val EXTRA_KIND = "blisswork.chat.kind"
  const val EXTRA_THREAD_ID = "blisswork.chat.threadId"
  const val EXTRA_PEER_ID = "blisswork.chat.peerId"
  const val EXTRA_PEER_NAME = "blisswork.chat.peerName"
  const val EXTRA_CHANNEL_NAME = "blisswork.chat.channelName"
  const val EXTRA_SEQ = "blisswork.chat.seq"
  /** Set on the tap PendingIntent only: MainActivity hands it to JS to open the conversation. */
  const val EXTRA_OPEN = "blisswork.chat.open"
  /** The headless task's action: "reply" | "read". */
  const val EXTRA_TASK_ACTION = "action"

  private const val X_MESSAGE_ID = "bw.messageId"
  private const val X_CLIENT_ID = "bw.clientId"
  /** On the notification itself: newest message seq, so Mark as read still knows it after a repost. */
  private const val X_SEQ = "bw.seq"

  /** Messages kept in one conversation's notification (older ones are dropped). */
  private const val MAX_MESSAGES = 8
  /** A reply that has not reported back by now is declared failed (JS never started, hung...). */
  private const val REPLY_TIMEOUT_MS = 60_000L
  private const val PREVIEW_MAX = 280

  private val lock = Any()
  private val main = Handler(Looper.getMainLooper())

  /** Message ids already shown by this process, so a replayed socket event cannot post twice. */
  private val seen = object : LinkedHashMap<String, Boolean>(64, 0.75f, false) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Boolean>?): Boolean = size > 256
  }

  private class PendingReply(val thread: ChatThread, val text: String)
  private val pendingReplies = ConcurrentHashMap<String, PendingReply>()

  data class ChatThread(
    val kind: String,
    val id: String,
    /** Chat only: the other person (what ChatConversation navigates with). */
    val peerId: String,
    val peerName: String,
    /** Channel only. */
    val channelName: String,
  ) {
    val isChannel: Boolean get() = kind == KIND_CHANNEL
    /** Conversation title: the channel, or for a 1:1 chat the other person. */
    val title: String get() = if (isChannel) "#$channelName" else peerName
  }

  data class Incoming(
    val messageId: String,
    val seq: Long,
    val senderId: String,
    val senderName: String,
    val text: String,
    val timeMs: Long,
  )

  // ── channel + permission state ───────────────────────────────────────────

  fun ensureChannel(ctx: Context) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    // Never re-create or "fix" an existing channel: the user owns its settings from then on.
    if (nm.getNotificationChannel(CHANNEL_ID) != null) return
    val channel = NotificationChannel(CHANNEL_ID, "Chat messages", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "New direct and channel messages in BlissWork, shown as pop-up banners with reply"
      enableVibration(true)
      vibrationPattern = longArrayOf(0, 250, 150, 250)
      enableLights(true)
      lightColor = Color.parseColor("#023c69")
      setShowBadge(true)
      lockscreenVisibility = android.app.Notification.VISIBILITY_PRIVATE
      setSound(
        RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION),
        AudioAttributes.Builder()
          .setUsage(AudioAttributes.USAGE_NOTIFICATION_COMMUNICATION_INSTANT)
          .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
          .build(),
      )
    }
    nm.createNotificationChannel(channel)
  }

  /** Channel importance as the USER currently has it, or -1 before the channel exists / pre-Android 8. */
  fun channelImportance(ctx: Context): Int {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return -1
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    return nm.getNotificationChannel(CHANNEL_ID)?.importance ?: -1
  }

  /** False when the app (or Android 13+ POST_NOTIFICATIONS) or this channel is switched off. */
  fun canNotify(ctx: Context): Boolean {
    if (!NotificationManagerCompat.from(ctx).areNotificationsEnabled()) return false
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      val importance = channelImportance(ctx)
      if (importance == NotificationManager.IMPORTANCE_NONE) return false
    }
    return true
  }

  // ── posting ──────────────────────────────────────────────────────────────

  fun notificationId(thread: ChatThread): Int = ("${thread.kind}:${thread.id}".hashCode() and 0x0fffffff)

  /**
   * Show (or extend) the conversation's notification. Returns false when nothing was posted:
   * notifications switched off, or this message was already shown.
   */
  fun post(ctx: Context, thread: ChatThread, m: Incoming): Boolean {
    val app = ctx.applicationContext
    ensureChannel(app)
    if (!canNotify(app)) return false
    synchronized(lock) {
      if (seen.containsKey(m.messageId)) return false
      val existing = existingStyle(app, thread)
      // Survives a process restart: the notification itself remembers which messages it holds.
      if (existing != null && existing.messages.any { it.extras.getString(X_MESSAGE_ID) == m.messageId }) {
        seen[m.messageId] = true
        return false
      }
      seen[m.messageId] = true
      val style = existing ?: newStyle(thread)
      val sender = person(m.senderId, m.senderName)
      style.addMessage(message(m.text, m.timeMs, sender).also { it.extras.putString(X_MESSAGE_ID, m.messageId) })
      notify(app, thread, trimmed(style), m.seq, m.timeMs, quiet = false)
    }
    return true
  }

  fun cancel(ctx: Context, thread: ChatThread) {
    (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).cancel(TAG, notificationId(thread))
  }

  fun cancel(ctx: Context, kind: String, threadId: String) =
    cancel(ctx, ChatThread(kind, threadId, "", "", ""))

  // ── action buttons ───────────────────────────────────────────────────────

  /** "Reply" with text typed into the notification. Does not open the app. */
  fun handleReply(ctx: Context, intent: Intent) {
    val app = ctx.applicationContext
    val thread = threadFrom(intent) ?: return
    val text = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(KEY_TEXT_REPLY)?.toString()?.trim().orEmpty()
    val seq = intent.getLongExtra(EXTRA_SEQ, 0L)
    if (text.isEmpty()) {
      // Nothing typed: just stop the "sending" spinner Android shows after any reply action.
      synchronized(lock) { repost(app, thread, seq, null) }
      return
    }
    val clientId = UUID.randomUUID().toString()
    pendingReplies[clientId] = PendingReply(thread, text)
    // Show the reply in the conversation right away (also what clears the spinner), quietly.
    synchronized(lock) {
      repost(app, thread, seq) { style ->
        style.addMessage(message(text, System.currentTimeMillis(), null).also { it.extras.putString(X_CLIENT_ID, clientId) })
      }
    }
    val started = startAction(
      app,
      Bundle().apply {
        putString(EXTRA_TASK_ACTION, "reply")
        putString("kind", thread.kind)
        putString("threadId", thread.id)
        putString("text", text)
        putString("clientId", clientId)
      },
    )
    if (!started) {
      finishReply(app, clientId, false, "blocked")
      return
    }
    main.postDelayed({ finishReply(app, clientId, false, "timeout") }, REPLY_TIMEOUT_MS)
  }

  /** "Mark as read": dismiss immediately, tell the backend through JS. Does not open the app. */
  fun handleMarkRead(ctx: Context, intent: Intent) {
    val app = ctx.applicationContext
    val thread = threadFrom(intent) ?: return
    cancel(app, thread)
    startAction(
      app,
      Bundle().apply {
        putString(EXTRA_TASK_ACTION, "read")
        putString("kind", thread.kind)
        putString("threadId", thread.id)
        putDouble("seq", intent.getLongExtra(EXTRA_SEQ, 0L).toDouble())
      },
    )
  }

  /**
   * JS (or the watchdog) reports the outcome of a reply. Success needs nothing: the reply is
   * already in the conversation. Failure swaps it for a visible "not sent" line that keeps the
   * typed text, and alerts once so the user knows to retry.
   */
  fun finishReply(ctx: Context, clientId: String, ok: Boolean, reason: String) {
    val pending = pendingReplies.remove(clientId) ?: return
    if (ok) return
    val app = ctx.applicationContext
    synchronized(lock) {
      val old = existingStyle(app, pending.thread) ?: newStyle(pending.thread)
      val fresh = copyStyle(old) { it.extras.getString(X_CLIENT_ID) != clientId }
      val system = Person.Builder().setName("BlissWork").setKey("bw-system").build()
      fresh.addMessage(message("Not sent (${reasonText(reason)}): ${clip(pending.text, 120)}", System.currentTimeMillis(), system))
      notify(app, pending.thread, trimmed(fresh), existingSeq(app, pending.thread), System.currentTimeMillis(), quiet = false)
    }
    Log.w(LOG, "reply not sent: $reason")
  }

  private fun reasonText(reason: String): String = when (reason) {
    "auth" -> "signed out - open BlissWork to sign in"
    "network" -> "no connection"
    "forbidden" -> "you can no longer post here"
    "server" -> "server error"
    "blocked", "timeout" -> "try again"
    else -> "try again"
  }

  private fun startAction(ctx: Context, extras: Bundle): Boolean = try {
    val svc = Intent(ctx, ChatActionService::class.java).putExtras(extras)
    // The device must not sleep between this broadcast returning and the service starting.
    HeadlessJsTaskService.acquireWakeLockNow(ctx)
    ctx.startService(svc) != null
  } catch (e: Exception) {
    // E.g. Android refusing a background service start. Never log extras (they hold message text).
    Log.w(LOG, "could not start the action service: ${e.javaClass.simpleName}")
    false
  }

  // ── building ─────────────────────────────────────────────────────────────

  private fun repost(ctx: Context, thread: ChatThread, seq: Long, edit: ((NotificationCompat.MessagingStyle) -> Unit)?) {
    val style = existingStyle(ctx, thread) ?: newStyle(thread)
    edit?.invoke(style)
    notify(ctx, thread, trimmed(style), maxOf(seq, existingSeq(ctx, thread)), System.currentTimeMillis(), quiet = true)
  }

  private fun newStyle(thread: ChatThread): NotificationCompat.MessagingStyle {
    val me = Person.Builder().setName("You").setKey("bw-self").build()
    val style = NotificationCompat.MessagingStyle(me)
    if (thread.isChannel) {
      // Group: the heads-up reads "#channel" with "Sender: message" under it.
      style.setConversationTitle(thread.title).setGroupConversation(true)
    } else {
      // 1:1: the heads-up title is the sender's name.
      style.setGroupConversation(false)
    }
    return style
  }

  private fun existingStyle(ctx: Context, thread: ChatThread): NotificationCompat.MessagingStyle? = try {
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    val id = notificationId(thread)
    nm.activeNotifications.firstOrNull { it.id == id && it.tag == TAG }
      ?.let { NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(it.notification) }
  } catch (e: Exception) {
    null
  }

  private fun existingSeq(ctx: Context, thread: ChatThread): Long = try {
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    val id = notificationId(thread)
    nm.activeNotifications.firstOrNull { it.id == id && it.tag == TAG }?.notification?.extras?.getLong(X_SEQ, 0L) ?: 0L
  } catch (e: Exception) {
    0L
  }

  private fun copyStyle(old: NotificationCompat.MessagingStyle, keep: (NotificationCompat.MessagingStyle.Message) -> Boolean): NotificationCompat.MessagingStyle {
    val fresh = NotificationCompat.MessagingStyle(old.user)
    fresh.setConversationTitle(old.conversationTitle)
    fresh.setGroupConversation(old.isGroupConversation)
    old.messages.filter(keep).forEach { fresh.addMessage(it) }
    return fresh
  }

  private fun trimmed(style: NotificationCompat.MessagingStyle): NotificationCompat.MessagingStyle {
    if (style.messages.size <= MAX_MESSAGES) return style
    val out = NotificationCompat.MessagingStyle(style.user)
    out.setConversationTitle(style.conversationTitle)
    out.setGroupConversation(style.isGroupConversation)
    style.messages.takeLast(MAX_MESSAGES).forEach { out.addMessage(it) }
    return out
  }

  private fun message(text: String, timeMs: Long, sender: Person?) =
    NotificationCompat.MessagingStyle.Message(clip(text, PREVIEW_MAX), timeMs, sender)

  private fun clip(text: String, max: Int): String {
    val flat = text.replace(Regex("\\s+"), " ").trim()
    return if (flat.length <= max) flat else flat.substring(0, max - 1).trimEnd() + "…"
  }

  private fun person(key: String, name: String): Person =
    Person.Builder().setName(name).setKey(key.ifBlank { name }).setIcon(avatar(name)).build()

  private fun notify(ctx: Context, thread: ChatThread, style: NotificationCompat.MessagingStyle, seq: Long, whenMs: Long, quiet: Boolean) {
    val id = notificationId(thread)
    val last = style.messages.lastOrNull()
    val lastSender = last?.person?.name?.toString()
    val title = if (thread.isChannel) thread.title else (lastSender ?: thread.title)
    val body = last?.text?.toString().orEmpty()

    val reply = NotificationCompat.Action.Builder(
      R.drawable.ic_stat_push,
      "Reply",
      PendingIntent.getBroadcast(ctx, id * 4 + 1, actionIntent(ctx, ACTION_REPLY, thread, seq), mutableFlags()),
    )
      .addRemoteInput(RemoteInput.Builder(KEY_TEXT_REPLY).setLabel("Reply").build())
      .setAllowGeneratedReplies(true)
      .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
      .setShowsUserInterface(false)
      .build()
    val markRead = NotificationCompat.Action.Builder(
      R.drawable.ic_stat_push,
      "Mark as read",
      PendingIntent.getBroadcast(ctx, id * 4 + 2, actionIntent(ctx, ACTION_MARK_READ, thread, seq), immutableFlags()),
    )
      .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_MARK_AS_READ)
      .setShowsUserInterface(false)
      .build()

    val publicVersion = NotificationCompat.Builder(ctx, CHANNEL_ID)
      .setSmallIcon(R.drawable.ic_stat_push)
      .setContentTitle("New message")
      .setColor(ContextCompat.getColor(ctx, R.color.colorPrimary))
      .build()

    val b = NotificationCompat.Builder(ctx, CHANNEL_ID)
      .setSmallIcon(R.drawable.ic_stat_push)
      .setColor(ContextCompat.getColor(ctx, R.color.colorPrimary))
      .setContentTitle(title)
      .setContentText(if (thread.isChannel && lastSender != null) "$lastSender: $body" else body)
      .setStyle(style)
      .setCategory(NotificationCompat.CATEGORY_MESSAGE)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setPublicVersion(publicVersion)
      .setWhen(whenMs)
      .setShowWhen(true)
      .setAutoCancel(true)
      // A quiet repost (our own reply appearing, spinner clearing) must not ring again.
      .setOnlyAlertOnce(quiet)
      .setContentIntent(PendingIntent.getActivity(ctx, id * 4, openIntent(ctx, thread), immutableFlags()))
      .addAction(reply)
      .addAction(markRead)
      .addExtras(Bundle().apply { putLong(X_SEQ, seq) })
    // Before Android 8 there is no channel to carry sound/vibration.
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) b.setDefaults(NotificationCompat.DEFAULT_ALL)

    // Android 13+: notify() without the runtime permission is dropped by the system; canNotify
    // already filtered that, this guards the race where it is revoked in between.
    try {
      NotificationManagerCompat.from(ctx).notify(TAG, id, b.build())
    } catch (e: SecurityException) {
      Log.w(LOG, "notify refused: notification permission missing")
    }
  }

  private fun mutableFlags(): Int =
    PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)

  private fun immutableFlags(): Int = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE

  /** Explicit (component-targeted) — required for a mutable PendingIntent on Android 14+. */
  private fun actionIntent(ctx: Context, action: String, thread: ChatThread, seq: Long): Intent =
    Intent(ctx, ChatNotificationReceiver::class.java).apply {
      this.action = action
      // A per-conversation data URI keeps each conversation's PendingIntents distinct.
      data = Uri.parse("blisswork-chat://$action/${thread.kind}/${thread.id}")
      putThreadExtras(thread)
      putExtra(EXTRA_SEQ, seq)
    }

  private fun openIntent(ctx: Context, thread: ChatThread): Intent =
    Intent(ctx, MainActivity::class.java).apply {
      // singleTask + these flags bring the existing task forward instead of starting a second one.
      addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
      data = Uri.parse("blisswork-chat://open/${thread.kind}/${thread.id}")
      putThreadExtras(thread)
      putExtra(EXTRA_OPEN, true)
      // Proof this intent was built by this app: MainActivity is exported, so a tap without it is ignored.
      putExtra(IntentTrust.EXTRA_TOKEN, IntentTrust.sign(ctx, "chat", thread.kind, thread.id))
    }

  private fun Intent.putThreadExtras(thread: ChatThread) {
    putExtra(EXTRA_KIND, thread.kind)
    putExtra(EXTRA_THREAD_ID, thread.id)
    putExtra(EXTRA_PEER_ID, thread.peerId)
    putExtra(EXTRA_PEER_NAME, thread.peerName)
    putExtra(EXTRA_CHANNEL_NAME, thread.channelName)
  }

  fun threadFrom(intent: Intent): ChatThread? {
    val kind = intent.getStringExtra(EXTRA_KIND) ?: return null
    val id = intent.getStringExtra(EXTRA_THREAD_ID) ?: return null
    if (kind != KIND_CHAT && kind != KIND_CHANNEL) return null
    return ChatThread(
      kind,
      id,
      intent.getStringExtra(EXTRA_PEER_ID).orEmpty(),
      intent.getStringExtra(EXTRA_PEER_NAME).orEmpty(),
      intent.getStringExtra(EXTRA_CHANNEL_NAME).orEmpty(),
    )
  }

  // ── avatar ───────────────────────────────────────────────────────────────

  private val PALETTE = intArrayOf(
    0xFF023C69.toInt(), 0xFF0F766E.toInt(), 0xFF7C3AED.toInt(), 0xFFB45309.toInt(),
    0xFFBE123C.toInt(), 0xFF1D4ED8.toInt(), 0xFF4D7C0F.toInt(), 0xFF9D174D.toInt(),
  )

  /** Round initials avatar, so the banner has a face like a messenger's, without fetching anything. */
  private fun avatar(name: String): IconCompat {
    val size = 128
    val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bmp)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    paint.color = PALETTE[(name.hashCode() and 0x7fffffff) % PALETTE.size]
    canvas.drawCircle(size / 2f, size / 2f, size / 2f, paint)
    paint.color = Color.WHITE
    paint.textAlign = Paint.Align.CENTER
    paint.textSize = size * 0.42f
    paint.typeface = Typeface.DEFAULT_BOLD
    canvas.drawText(initials(name), size / 2f, size / 2f - (paint.descent() + paint.ascent()) / 2f, paint)
    return IconCompat.createWithBitmap(bmp)
  }

  private fun initials(name: String): String {
    val words = name.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (words.isEmpty()) return "?"
    val first = String(Character.toChars(words.first().codePointAt(0))).uppercase()
    val second = if (words.size > 1) String(Character.toChars(words.last().codePointAt(0))).uppercase() else ""
    return first + second
  }
}
