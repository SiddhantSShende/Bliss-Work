package com.mayank2109.blissworkmobile

import android.content.Context
import android.util.Base64
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Proof that a launch of the (exported) MainActivity came from a PendingIntent THIS app built (security
 * findings F-11 / F-13).
 *
 * MainActivity has to be exported (launcher + blisswork:// links), so any installed app can start it with
 * any extras. The incoming-call and chat-notification PendingIntents therefore carry [EXTRA_TOKEN]: an
 * HMAC-SHA256 over the intent's own fields, keyed with a random 256-bit secret that lives only in this app's
 * private storage. Other apps cannot read that secret or the PendingIntent's extras, so they cannot mint a
 * token; [onActivityIntent] handlers ignore (never act on) an intent whose token is missing or wrong.
 *
 * The key is persisted (not per-process) on purpose: a notification posted before the process died must
 * still be tappable afterwards. Notifications posted by an older build carry no token; tapping one just opens
 * the app without the deep link/ring action.
 */
object IntentTrust {
  const val EXTRA_TOKEN = "blisswork.intent.token"

  private const val PREFS = "blisswork_intent_trust"
  private const val KEY_PREF = "k1"
  private const val MAC = "HmacSHA256"

  @Volatile private var cached: ByteArray? = null

  @Synchronized
  private fun key(ctx: Context): ByteArray {
    cached?.let { return it }
    val prefs = ctx.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    val stored = prefs.getString(KEY_PREF, null)?.let { runCatching { Base64.decode(it, Base64.NO_WRAP) }.getOrNull() }
    val k = if (stored != null && stored.size == 32) {
      stored
    } else {
      val fresh = ByteArray(32).also { SecureRandom().nextBytes(it) }
      // commit(): the key must be on disk before any PendingIntent signed with it can be used.
      prefs.edit().putString(KEY_PREF, Base64.encodeToString(fresh, Base64.NO_WRAP)).commit()
      fresh
    }
    cached = k
    return k
  }

  /** Token for [purpose] ("call" / "chat") over [parts], which are length-prefixed so they cannot run together. */
  fun sign(ctx: Context, purpose: String, vararg parts: String): String {
    val mac = Mac.getInstance(MAC)
    mac.init(SecretKeySpec(key(ctx), MAC))
    mac.update(purpose.toByteArray(Charsets.UTF_8))
    for (p in parts) {
      val b = p.toByteArray(Charsets.UTF_8)
      mac.update(byteArrayOf(0x1f))
      mac.update(b.size.toString().toByteArray(Charsets.UTF_8))
      mac.update(byteArrayOf(0x1e))
      mac.update(b)
    }
    return mac.doFinal().joinToString("") { "%02x".format(it) }
  }

  /** True only for a token [sign] would produce for exactly these fields. Constant-time; fails closed on any error. */
  fun verify(ctx: Context, token: String?, purpose: String, vararg parts: String): Boolean {
    if (token.isNullOrEmpty()) return false
    return try {
      MessageDigest.isEqual(
        sign(ctx, purpose, *parts).toByteArray(Charsets.UTF_8),
        token.toByteArray(Charsets.UTF_8),
      )
    } catch (_: Exception) {
      false
    }
  }
}
