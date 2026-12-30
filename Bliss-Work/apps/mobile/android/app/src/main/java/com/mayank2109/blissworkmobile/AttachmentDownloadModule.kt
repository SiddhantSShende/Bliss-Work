package com.mayank2109.blissworkmobile

import android.Manifest
import android.content.ContentValues
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.core.content.ContextCompat
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod
import com.facebook.react.modules.core.DeviceEventManagerModule
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Saves a chat/channel attachment to the device's public Downloads folder.
 *
 * The caller hands over the attachment's own short-lived SIGNED url (minted by the app's authenticated
 * attachment-links call) — this module adds no credentials of its own and never writes the url anywhere, so
 * a file is no more reachable than it already was to this user. It streams the response straight to disk
 * (no whole-file buffer in memory) and reports real byte progress.
 *
 * Where it lands, per Android version:
 *  - Android 10+ (API 29+): MediaStore.Downloads with RELATIVE_PATH = Download/. Scoped storage means NO
 *    storage permission is needed (or asked for). The row is IS_PENDING while writing so no other app sees
 *    a half-written file, and is deleted again if the download fails or is cancelled.
 *  - Android 9 and below: the public Download directory, which needs WRITE_EXTERNAL_STORAGE; the JS side
 *    asks for it first and this refuses with PERMISSION if it is missing.
 *
 * The name is the attachment's original name (extension kept); if a file of that name already exists the
 * system / uniqueFile() adds " (1)" rather than overwriting someone's earlier download.
 *
 * Errors are rejected with a short CODE the JS side maps to words: EXPIRED (401/403/410 — the signed link
 * ran out), NOT_FOUND, HTTP_<status>, NETWORK, INCOMPLETE, STORAGE, PERMISSION, CANCELLED, BAD_URL,
 * ALREADY_RUNNING, TOO_LARGE.
 *
 * Hardening (security finding F-12): only https links are accepted (a signed link is always https; http and every
 * other scheme are BAD_URL), and the number of bytes written is bounded by maxAllowedBytes() — a declared
 * Content-Length over the bound is refused before anything is written, and a body that runs past it (including a
 * chunked body with no length) is aborted and cleaned up as TOO_LARGE, so a wrong or hostile link cannot fill Downloads.
 */
class AttachmentDownloadModule(private val reactContext: ReactApplicationContext) : ReactContextBaseJavaModule(reactContext) {

  override fun getName() = "AttachmentDownload"

  private val executor = Executors.newCachedThreadPool()
  private val cancelled = ConcurrentHashMap<String, AtomicBoolean>()

  @ReactMethod
  fun download(id: String, url: String, fileName: String, mimeType: String, expectedBytes: Double, promise: Promise) {
    val flag = AtomicBoolean(false)
    if (cancelled.putIfAbsent(id, flag) != null) {
      promise.reject("ALREADY_RUNNING", "This file is already downloading.")
      return
    }
    executor.execute {
      try {
        run(id, url, fileName, mimeType, expectedBytes.toLong(), flag, promise)
      } catch (e: DownloadFailure) {
        promise.reject(e.code, e.message)
      } catch (e: Throwable) {
        // Deliberately not including e.message: it can echo the request url, which carries the signature.
        promise.reject("NETWORK", "The download failed.")
      } finally {
        cancelled.remove(id)
      }
    }
  }

  @ReactMethod
  fun cancel(id: String) {
    cancelled[id]?.set(true)
  }

  // NativeEventEmitter requirements.
  @ReactMethod fun addListener(eventName: String) {}
  @ReactMethod fun removeListeners(count: Int) {}

  private class DownloadFailure(val code: String, message: String) : Exception(message)

  private fun run(id: String, url: String, rawName: String, rawMime: String, expectedBytes: Long, cancel: AtomicBoolean, promise: Promise) {
    val parsed = try { URL(url) } catch (e: Exception) { throw DownloadFailure("BAD_URL", "Invalid download link.") }
    // https only: the signed link is minted by our API over https; a cleartext or other-scheme link is never legitimate.
    if (!parsed.protocol.equals("https", ignoreCase = true)) throw DownloadFailure("BAD_URL", "Invalid download link.")
    val maxBytes = maxAllowedBytes(expectedBytes)

    val name = safeFileName(rawName)
    val mime = resolveMime(name, rawMime)

    val conn = (parsed.openConnection() as HttpURLConnection).apply {
      connectTimeout = 15_000
      readTimeout = 30_000
      instanceFollowRedirects = true
      requestMethod = "GET"
      // Identity so Content-Length is the real file size (progress and the completeness check rely on it).
      setRequestProperty("Accept-Encoding", "identity")
    }

    var uri: Uri? = null
    var legacyFile: File? = null
    var out: OutputStream? = null
    try {
      val status = try { conn.responseCode } catch (e: IOException) { throw DownloadFailure("NETWORK", "No connection.") }
      when {
        status in 200..299 -> Unit
        status == 401 || status == 403 || status == 410 -> throw DownloadFailure("EXPIRED", "The download link has expired.")
        status == 404 -> throw DownloadFailure("NOT_FOUND", "The file is no longer available.")
        else -> throw DownloadFailure("HTTP_$status", "The server answered $status.")
      }
      val headerLength = conn.contentLengthLong
      if (headerLength > maxBytes) throw DownloadFailure("TOO_LARGE", "The file is larger than expected.")
      val total = if (headerLength > 0) headerLength else if (expectedBytes > 0) expectedBytes else -1L

      var finalName = name
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val values = ContentValues().apply {
          put(MediaStore.Downloads.DISPLAY_NAME, name)
          put(MediaStore.Downloads.MIME_TYPE, mime)
          put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
          put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val resolver = reactContext.contentResolver
        uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: throw DownloadFailure("STORAGE", "Couldn't create the file in Downloads.")
        out = resolver.openOutputStream(uri) ?: throw DownloadFailure("STORAGE", "Couldn't open the file in Downloads.")
      } else {
        if (ContextCompat.checkSelfPermission(reactContext, Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED) {
          throw DownloadFailure("PERMISSION", "Storage permission is needed to save files on this Android version.")
        }
        val dir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        if (!dir.exists() && !dir.mkdirs()) throw DownloadFailure("STORAGE", "Couldn't open the Downloads folder.")
        val target = uniqueFile(dir, name)
        legacyFile = target
        finalName = target.name
        out = FileOutputStream(target)
      }

      val sink: OutputStream = out ?: throw DownloadFailure("STORAGE", "Couldn't open the destination file.")
      var written = 0L
      var lastEmit = 0L
      try {
        conn.inputStream.use { input ->
          val buffer = ByteArray(32 * 1024)
          while (true) {
            if (cancel.get()) throw DownloadFailure("CANCELLED", "Download cancelled.")
            val n = input.read(buffer)
            if (n < 0) break
            sink.write(buffer, 0, n)
            written += n
            if (written > maxBytes) throw DownloadFailure("TOO_LARGE", "The file is larger than expected.")
            val now = System.nanoTime()
            if (now - lastEmit > 100_000_000L) {
              lastEmit = now
              emitProgress(id, written, total)
            }
          }
        }
        sink.flush()
      } catch (e: DownloadFailure) {
        throw e
      } catch (e: IOException) {
        throw DownloadFailure("NETWORK", "The connection was interrupted.")
      }
      // A connection that closed early can end the stream "cleanly": never keep a short file as if it were whole.
      if (headerLength > 0 && written != headerLength) throw DownloadFailure("INCOMPLETE", "The download was interrupted.")
      emitProgress(id, written, if (total > 0) total else written)

      sink.close()
      out = null
      if (uri != null) {
        val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
        val saved: Uri = uri
        reactContext.contentResolver.update(saved, done, null, null)
        // The system may have renamed it (" (1)") to avoid a clash: report the name it really has.
        reactContext.contentResolver.query(saved, arrayOf(MediaStore.Downloads.DISPLAY_NAME), null, null, null)?.use { c ->
          if (c.moveToFirst()) finalName = c.getString(0) ?: finalName
        }
      }
      val result = Arguments.createMap().apply {
        putString("uri", uri?.toString() ?: legacyFile?.let { Uri.fromFile(it).toString() } ?: "")
        putString("fileName", finalName)
        putDouble("bytes", written.toDouble())
      }
      uri = null // success: keep it
      legacyFile = null
      promise.resolve(result)
    } finally {
      try { out?.close() } catch (_: Exception) {}
      conn.disconnect()
      // Failed or cancelled: leave nothing half-written behind.
      uri?.let { try { reactContext.contentResolver.delete(it, null, null) } catch (_: Exception) {} }
      legacyFile?.let { try { it.delete() } catch (_: Exception) {} }
    }
  }

  private fun emitProgress(id: String, loaded: Long, total: Long) {
    if (!reactContext.hasActiveReactInstance()) return
    val map = Arguments.createMap().apply {
      putString("id", id)
      putDouble("loaded", loaded.toDouble())
      putDouble("total", total.toDouble())
    }
    reactContext.getJSModule(DeviceEventManagerModule.RCTDeviceEventEmitter::class.java).emit("AttachmentDownloadProgress", map)
  }

  companion object {
    /** Absolute ceiling for one download: 10x the default server upload limit (MEDIA_MAX_BYTES = 100 MiB, which operators may raise). */
    const val ABSOLUTE_MAX_BYTES = 1024L * 1024L * 1024L

    /** Slack over the size the app expects, for metadata that is a little off: the larger of double the size or +8 MiB. */
    private const val MIN_SLACK_BYTES = 8L * 1024L * 1024L

    /**
     * The most bytes one download may write. With a known size (the attachment's own size from the message) it is the
     * larger of 2x that size and that size + 8 MiB, never above ABSOLUTE_MAX_BYTES; with an unknown size (0 or less)
     * it is ABSOLUTE_MAX_BYTES. A legitimate attachment never exceeds the server's upload limit, which is below both.
     */
    fun maxAllowedBytes(expectedBytes: Long): Long {
      // Also guards the arithmetic below against overflow for an absurd declared size.
      if (expectedBytes <= 0L || expectedBytes >= ABSOLUTE_MAX_BYTES / 2) return ABSOLUTE_MAX_BYTES
      val padded = maxOf(expectedBytes * 2, expectedBytes + MIN_SLACK_BYTES)
      return minOf(padded, ABSOLUTE_MAX_BYTES)
    }

    /** Keep the name people gave the file; only drop what the file system can't hold. Extension is preserved. */
    fun safeFileName(raw: String): String {
      val base = raw.substringAfterLast('/').substringAfterLast('\\')
      var cleaned = base.replace(Regex("[\\u0000-\\u001f\\\\/:*?\"<>|]"), "_").trim().trimStart('.')
      if (cleaned.isEmpty()) cleaned = "attachment"
      if (cleaned.length > 200) {
        val dot = cleaned.lastIndexOf('.')
        val ext = if (dot > 0 && cleaned.length - dot <= 12) cleaned.substring(dot) else ""
        cleaned = cleaned.substring(0, 200 - ext.length) + ext
      }
      return cleaned
    }

    /**
     * The type to file it under. The extension wins when the system knows it: MediaStore renames a file whose
     * extension disagrees with its type ("report.docx" sniffed as application/zip would become
     * "report.docx.zip"), and the original name is what the person expects to see.
     */
    fun resolveMime(name: String, provided: String): String {
      val ext = name.substringAfterLast('.', "").lowercase()
      val fromExt = if (ext.isNotEmpty()) MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) else null
      return fromExt ?: provided.ifBlank { "application/octet-stream" }
    }

    fun uniqueFile(dir: File, name: String): File {
      var candidate = File(dir, name)
      if (!candidate.exists()) return candidate
      val dot = name.lastIndexOf('.')
      val stem = if (dot > 0) name.substring(0, dot) else name
      val ext = if (dot > 0) name.substring(dot) else ""
      var n = 1
      while (candidate.exists()) {
        candidate = File(dir, "$stem ($n)$ext")
        n++
      }
      return candidate
    }
  }
}
