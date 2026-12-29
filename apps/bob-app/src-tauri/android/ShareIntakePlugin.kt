package org.bobagent.share

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.webkit.WebView
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.lang.ref.WeakReference
import java.util.ArrayDeque
import java.util.UUID
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

@InvokeArg
class ShareBatchArgs {
    var batch_id: String? = null
}

/**
 * Explicit Android ACTION_SEND / ACTION_SEND_MULTIPLE share intake plugin.
 *
 * Privacy boundaries (GENOME §07.4 / BOB-D-025):
 * - Captures ONLY explicit user-initiated ACTION_SEND / ACTION_SEND_MULTIPLE intents.
 * - NEVER scans MediaStore, /DCIM/Screenshots, notifications, or clipboard.
 * - NEVER saves to long-term storage or uploads to cloud/Remote Home automatically.
 * - Performs all ContentResolver queries, stream copying, and staging cleanup off the
 *   UI thread on a dedicated single-thread ExecutorService.
 * - Stages shared content:// streams strictly inside app-private cache/share-intake-staging/
 *   with strict item count (<= 10) and file size (<= 25 MiB) caps, sanitized filenames,
 *   pre-write canonical containment verification, startup orphan sweep, and two-phase
 *   commit acknowledgement (peek -> Rust persist -> acknowledgePendingShare).
 */
@TauriPlugin
class ShareIntakePlugin(private val host: Activity) : Plugin(host) {
    companion object {
        private const val STAGING_DIR_NAME = "share-intake-staging"
        private const val MAX_ITEMS = 10
        private const val MAX_FILE_BYTES = 25L * 1024L * 1024L
        private const val MAX_TEXT_BYTES = 64 * 1024
        private const val MAX_PENDING_BATCHES = 8
        private const val EXTRA_PROCESSED = "org.bobagent.share.BOB_PROCESSED"
        private const val EVENT_RECEIVED = "share_intake_received"
        private const val WINDOW_NOTIFY_JS =
            "window.dispatchEvent(new CustomEvent('bob:share-intake-received'))"
        private val LOCK = Any()
    }

    private data class StagedItem(
        val itemId: String,
        val kind: String,
        val mimeType: String,
        val displayName: String,
        val textContent: String?,
        val stagedPath: String?,
        val sizeBytes: Long,
    ) {
        fun toJson(): JSONObject = JSONObject().apply {
            put("item_id", itemId)
            put("kind", kind)
            put("mime_type", mimeType)
            put("display_name", displayName)
            put("text_content", textContent ?: JSONObject.NULL)
            put("staged_path", stagedPath ?: JSONObject.NULL)
            put("size_bytes", sizeBytes)
        }
    }

    private data class ShareBatch(
        val batchId: String,
        val receivedAtMs: Long,
        val sourceHint: String,
        val items: List<StagedItem>,
    ) {
        fun toJson(): JSONObject = JSONObject().apply {
            put("batch_id", batchId)
            put("received_at_ms", receivedAtMs)
            put("source_hint", sourceHint)
            put("items", JSONArray().apply {
                for (item in items) put(item.toJson())
            })
        }
    }

    private data class IntentSnapshot(
        val action: String,
        val fallbackMime: String,
        val uris: List<Uri>,
        val sharedText: String?,
        val subject: String?,
    )

    private val pendingQueue = ArrayDeque<ShareBatch>()
    private val ioExecutor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "bob-share-intake-io").apply { isDaemon = true }
    }

    @Volatile
    private var activeWebView: WeakReference<WebView>? = null

    override fun load(webView: WebView) {
        super.load(webView)
        activeWebView = WeakReference(webView)
        val initialSnapshot = extractIntentSnapshot(host.intent)
        ioExecutor.execute {
            if (initialSnapshot != null) {
                stageAndEnqueue(initialSnapshot)
            }
            sweepOrphanedStagingFiles()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val snapshot = extractIntentSnapshot(intent) ?: return
        ioExecutor.execute {
            stageAndEnqueue(snapshot)
        }
    }

    private fun extractIntentSnapshot(intent: Intent?): IntentSnapshot? {
        if (intent == null) return null
        val action = intent.action ?: return null
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return null
        if (intent.getBooleanExtra(EXTRA_PROCESSED, false)) return null
        intent.putExtra(EXTRA_PROCESSED, true)

        val uris = if (action == Intent.ACTION_SEND) {
            extractSingleUri(intent)?.let { listOf(it) } ?: emptyList()
        } else {
            extractMultipleUris(intent)
        }
        val sharedText = try {
            intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
                ?: intent.getStringExtra(Intent.EXTRA_TEXT)
        } catch (_: Exception) {
            null
        }
        val subject = try {
            intent.getStringExtra(Intent.EXTRA_SUBJECT)
        } catch (_: Exception) {
            null
        }
        return IntentSnapshot(
            action = action,
            fallbackMime = intent.type ?: "application/octet-stream",
            uris = uris,
            sharedText = sharedText,
            subject = subject,
        )
    }

    private fun stagingRoot(): File {
        val dir = File(host.cacheDir.canonicalFile, STAGING_DIR_NAME)
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return dir.canonicalFile
    }

    private fun sanitizeFileName(raw: String?, fallback: String): String {
        val base = (raw ?: "").replace('\u0000', '_')
        val tail = base.substringAfterLast('/').substringAfterLast('\\')
        val cleaned = buildString {
            for (ch in tail) {
                when {
                    ch.code < 0x20 || ch.code == 0x7F -> append('_')
                    ch in charArrayOf('<', '>', ':', '"', '/', '\\', '|', '?', '*') -> append('_')
                    else -> append(ch)
                }
            }
        }.trim().trim('.').replace("..", "_").trim().trim('.')
        val capped = if (cleaned.length > 120) {
            val dot = cleaned.lastIndexOf('.')
            if (dot in 1 until cleaned.length - 1 && cleaned.length - dot <= 16) {
                val ext = cleaned.substring(dot)
                cleaned.substring(0, 120 - ext.length) + ext
            } else {
                cleaned.substring(0, 120)
            }
        } else {
            cleaned
        }
        return if (capped.isBlank() || capped.all { it == '_' || it == '.' || it.isWhitespace() }) {
            fallback
        } else {
            capped
        }
    }

    private fun isHttpUrl(value: String): Boolean {
        val trimmed = value.trim()
        if (trimmed.isEmpty() || trimmed.any { it.isWhitespace() }) return false
        return trimmed.startsWith("http://", ignoreCase = true) ||
            trimmed.startsWith("https://", ignoreCase = true)
    }

    private fun queryDisplayName(uri: Uri, fallback: String): String {
        try {
            host.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) {
                        val name = cursor.getString(idx)
                        if (!name.isNullOrBlank()) {
                            return sanitizeFileName(name, fallback)
                        }
                    }
                }
            }
        } catch (_: Exception) {
        }
        return sanitizeFileName(uri.lastPathSegment, fallback)
    }

    private fun stageUri(
        uri: Uri,
        fallbackMime: String,
        batchDir: File,
        stagingCanonical: File,
        index: Int,
    ): StagedItem? {
        val scheme = uri.scheme?.lowercase() ?: ""
        if (scheme != "content") {
            return null
        }
        val mime = try {
            (host.contentResolver.getType(uri) ?: fallbackMime).ifBlank { "application/octet-stream" }
        } catch (_: Exception) {
            fallbackMime.ifBlank { "application/octet-stream" }
        }
        val kind = if (mime.startsWith("image/", ignoreCase = true)) "image" else "file"
        val fallbackName = if (kind == "image") "shared_image_$index.jpg" else "shared_file_$index"
        val displayName = queryDisplayName(uri, fallbackName)
        val itemId = "item-$index"

        // Verify batch directory and target canonical containment BEFORE opening output stream.
        val rootPrefix = stagingCanonical.path + File.separator
        val batchCanonical = try {
            batchDir.canonicalFile
        } catch (_: Exception) {
            return null
        }
        if (!batchCanonical.isDirectory || !batchCanonical.path.startsWith(rootPrefix)) {
            return null
        }
        val target = File(batchCanonical, "${itemId}_$displayName")
        val targetCanonicalPre = try {
            target.canonicalFile
        } catch (_: Exception) {
            return null
        }
        if (target.exists() || !targetCanonicalPre.path.startsWith(batchCanonical.path + File.separator)) {
            return null
        }

        var totalBytes = 0L
        var exceeded = false
        try {
            host.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(targetCanonicalPre).use { output ->
                    val buffer = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        totalBytes += read.toLong()
                        if (totalBytes > MAX_FILE_BYTES) {
                            exceeded = true
                            break
                        }
                        output.write(buffer, 0, read)
                    }
                    output.flush()
                }
            } ?: return null
        } catch (_: Exception) {
            targetCanonicalPre.delete()
            return null
        }

        if (exceeded || !targetCanonicalPre.isFile) {
            targetCanonicalPre.delete()
            return null
        }

        val canonicalTarget = try {
            targetCanonicalPre.canonicalFile
        } catch (_: Exception) {
            targetCanonicalPre.delete()
            return null
        }
        if (!canonicalTarget.path.startsWith(rootPrefix)) {
            targetCanonicalPre.delete()
            return null
        }

        return StagedItem(
            itemId = itemId,
            kind = kind,
            mimeType = mime,
            displayName = displayName,
            textContent = null,
            stagedPath = canonicalTarget.path,
            sizeBytes = totalBytes,
        )
    }

    private fun extractSingleUri(intent: Intent): Uri? {
        return try {
            val stream: Uri? = if (Build.VERSION.SDK_INT >= 33) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            if (stream != null) return stream
            val clip = intent.clipData
            if (clip != null && clip.itemCount > 0) clip.getItemAt(0).uri else null
        } catch (_: Exception) {
            null
        }
    }

    private fun extractMultipleUris(intent: Intent): List<Uri> {
        val result = ArrayList<Uri>()
        try {
            val list: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= 33) {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
            }
            if (list != null) {
                for (u in list) {
                    if (result.size >= MAX_ITEMS) break
                    result.add(u)
                }
            }
            if (result.isEmpty()) {
                val clip = intent.clipData
                if (clip != null) {
                    for (i in 0 until clip.itemCount) {
                        if (result.size >= MAX_ITEMS) break
                        clip.getItemAt(i).uri?.let { result.add(it) }
                    }
                }
            }
        } catch (_: Exception) {
        }
        return result
    }

    private fun truncateUtf8Boundary(text: String, maxBytes: Int): String {
        if (text.toByteArray(Charsets.UTF_8).size <= maxBytes) return text
        var index = 0
        var byteCount = 0
        while (index < text.length) {
            val cp = text.codePointAt(index)
            val cpBytes = when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (byteCount + cpBytes > maxBytes) break
            byteCount += cpBytes
            index += Character.charCount(cp)
        }
        return text.substring(0, index)
    }

    private fun buildTextItem(rawText: String, subject: String?, index: Int): StagedItem? {
        val trimmed = rawText.replace("\u0000", "").trim()
        if (trimmed.isEmpty()) return null
        val bounded = truncateUtf8Boundary(trimmed, MAX_TEXT_BYTES)
        if (bounded.isEmpty()) return null
        val kind = if (isHttpUrl(bounded)) "url" else "text"
        val fallback = if (kind == "url") "shared_link" else "shared_text"
        val displayName = sanitizeFileName(
            subject?.takeIf { it.isNotBlank() } ?: bounded.lineSequence().firstOrNull()?.take(60),
            fallback,
        )
        return StagedItem(
            itemId = "item-$index",
            kind = kind,
            mimeType = "text/plain",
            displayName = displayName,
            textContent = bounded,
            stagedPath = null,
            sizeBytes = bounded.toByteArray(Charsets.UTF_8).size.toLong(),
        )
    }

    private fun stageAndEnqueue(snapshot: IntentSnapshot) {
        val batchId = "share-${System.currentTimeMillis()}-${UUID.randomUUID().toString().take(8)}"
        val receivedAtMs = System.currentTimeMillis()
        val stagingCanonical = try {
            stagingRoot()
        } catch (_: Exception) {
            return
        }
        val batchDir = File(stagingCanonical, batchId)
        val items = ArrayList<StagedItem>()
        var nextIndex = 1

        if (snapshot.uris.isNotEmpty()) {
            batchDir.mkdirs()
            for (uri in snapshot.uris) {
                if (items.size >= MAX_ITEMS) break
                stageUri(uri, snapshot.fallbackMime, batchDir, stagingCanonical, nextIndex)?.let {
                    items.add(it)
                    nextIndex += 1
                }
            }
        }
        if (!snapshot.sharedText.isNullOrBlank() && items.size < MAX_ITEMS) {
            buildTextItem(snapshot.sharedText, snapshot.subject, nextIndex)?.let {
                items.add(it)
            }
        }

        if (items.isEmpty()) {
            if (batchDir.exists()) batchDir.delete()
            return
        }

        val batch = ShareBatch(
            batchId = batchId,
            receivedAtMs = receivedAtMs,
            sourceHint = "android_share_sheet",
            items = items,
        )

        var evicted: ShareBatch? = null
        synchronized(LOCK) {
            while (pendingQueue.size >= MAX_PENDING_BATCHES) {
                evicted = pendingQueue.pollFirst()
            }
            pendingQueue.addLast(batch)
        }
        if (evicted != null) {
            deleteBatchStagedFiles(evicted!!, stagingCanonical)
        }

        notifyWebViewShareReceived(batch)
    }

    private fun notifyWebViewShareReceived(batch: ShareBatch) {
        host.runOnUiThread {
            try {
                trigger(
                    EVENT_RECEIVED,
                    JSObject().apply {
                        put("batch_id", batch.batchId)
                        put("item_count", batch.items.size)
                    },
                )
            } catch (_: Exception) {
            }
            try {
                activeWebView?.get()?.evaluateJavascript(WINDOW_NOTIFY_JS, null)
            } catch (_: Exception) {
            }
        }
    }

    private fun sweepOrphanedStagingFiles() {
        val stagingCanonical = try {
            stagingRoot()
        } catch (_: Exception) {
            return
        }
        val rootPrefix = stagingCanonical.path + File.separator
        val referenced = HashSet<String>()
        synchronized(LOCK) {
            for (batch in pendingQueue) {
                referenced.add(File(stagingCanonical, batch.batchId).canonicalPath)
                for (item in batch.items) {
                    item.stagedPath?.let { p ->
                        try {
                            referenced.add(File(p).canonicalPath)
                        } catch (_: Exception) {
                        }
                    }
                }
            }
        }
        val children = stagingCanonical.listFiles() ?: return
        for (entry in children) {
            try {
                val canonical = entry.canonicalFile
                if (!canonical.path.startsWith(rootPrefix)) continue
                if (referenced.contains(canonical.path)) continue
                if (canonical.isDirectory) {
                    val subFiles = canonical.listFiles() ?: emptyArray()
                    for (sub in subFiles) {
                        val subCanon = sub.canonicalFile
                        if (subCanon.path.startsWith(rootPrefix) && !referenced.contains(subCanon.path) && subCanon.isFile) {
                            subCanon.delete()
                        }
                    }
                    canonical.delete()
                } else if (canonical.isFile) {
                    canonical.delete()
                }
            } catch (_: Exception) {
            }
        }
    }

    private fun deleteBatchStagedFiles(batch: ShareBatch, stagingCanonical: File): Int {
        var deleted = 0
        val parents = HashSet<File>()
        val rootPrefix = stagingCanonical.path + File.separator
        for (item in batch.items) {
            val rawPath = item.stagedPath ?: continue
            try {
                val file = File(rawPath)
                if (!file.exists()) continue
                val canonical = file.canonicalFile
                if (!canonical.path.startsWith(rootPrefix) || !canonical.isFile) {
                    continue
                }
                canonical.parentFile?.let { parents.add(it) }
                if (canonical.delete()) {
                    deleted += 1
                }
            } catch (_: Exception) {
            }
        }
        for (parent in parents) {
            try {
                val canonParent = parent.canonicalFile
                if (canonParent.path.startsWith(rootPrefix) && canonParent.isDirectory) {
                    canonParent.delete()
                }
            } catch (_: Exception) {
            }
        }
        return deleted
    }

    private fun popBatchLocked(requestedBatchId: String?, requireExactMatch: Boolean): ShareBatch? {
        val targetId = requestedBatchId?.trim()?.takeIf { it.isNotEmpty() }
        if (targetId == null) {
            return if (requireExactMatch) null else pendingQueue.pollFirst()
        }
        val iter = pendingQueue.iterator()
        while (iter.hasNext()) {
            val candidate = iter.next()
            if (candidate.batchId == targetId) {
                iter.remove()
                return candidate
            }
        }
        return null
    }

    @Command
    fun peekPendingShare(invoke: Invoke) {
        val head = synchronized(LOCK) { pendingQueue.peekFirst() }
        val response = JSObject()
        response.put("payload", head?.toJson() ?: JSONObject.NULL)
        invoke.resolve(response)
    }

    /**
     * Phase-2 commit acknowledgement: called by Rust ONLY after local persistence
     * (or ephemeral handoff) succeeds. Pops the exact batch_id and deletes all staged
     * temp files on the background I/O executor.
     */
    @Command
    fun acknowledgePendingShare(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(ShareBatchArgs::class.java)
        } catch (_: Exception) {
            ShareBatchArgs()
        }
        ioExecutor.execute {
            val removed = synchronized(LOCK) { popBatchLocked(args.batch_id, requireExactMatch = true) }
            val deleted = if (removed != null) {
                try {
                    deleteBatchStagedFiles(removed, stagingRoot())
                } catch (_: Exception) {
                    0
                }
            } else {
                0
            }
            val response = JSObject().apply {
                put("batch_id", removed?.batchId ?: JSONObject.NULL)
                put("acknowledged", removed != null)
                put("discarded", removed != null)
                put("cleaned_staged_files", deleted)
            }
            invoke.resolve(response)
        }
    }

    @Command
    fun discardPendingShare(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(ShareBatchArgs::class.java)
        } catch (_: Exception) {
            ShareBatchArgs()
        }
        ioExecutor.execute {
            val removed = synchronized(LOCK) { popBatchLocked(args.batch_id, requireExactMatch = false) }
            val deleted = if (removed != null) {
                try {
                    deleteBatchStagedFiles(removed, stagingRoot())
                } catch (_: Exception) {
                    0
                }
            } else {
                0
            }
            val response = JSObject().apply {
                put("batch_id", removed?.batchId ?: JSONObject.NULL)
                put("discarded", removed != null)
                put("cleaned_staged_files", deleted)
            }
            invoke.resolve(response)
        }
    }
}
