package app.mellownext.lab

import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.security.MessageDigest
import org.json.JSONObject

/** The list manager keeps its files in a folder of its own inside `data`. `shipped` is the unpacked copy from the APK. */
internal class FilterFolders(val data: File, val shipped: File)

internal const val SHIPPED = "blocking"
internal const val SHIPPED_INDEX = "index.txt"

/**
 * Unpacks the shipped lists and the scriptlet library once for each version of them. The index
 * comes from the build and names every file with its SHA-256. Start-up and the first page need no
 * network because of this copy. Blocks, so call it off the main thread.
 */
internal fun unpackFilters(parent: File, asset: (String) -> InputStream): FilterFolders {
    val index = asset(SHIPPED_INDEX).use { it.readBytes() }
    val root = File(parent, "blocking-shipped")
    val target = File(root, sha256(index).take(32))
    if (!target.isDirectory) {
        check(root.isDirectory || root.mkdirs())
        val partial = File.createTempFile("unpack", "", root)
        check(partial.delete() && partial.mkdir())
        try {
            unpack(index.decodeToString(), partial, asset)
            check(partial.renameTo(target))
        } finally {
            partial.deleteRecursively()
        }
    }
    // The list manager keeps what it compiled elsewhere. Nothing reads an older copy.
    root.listFiles()?.filter { it != target }?.forEach { it.deleteRecursively() }
    return FilterFolders(parent, target)
}

private fun unpack(index: String, folder: File, asset: (String) -> InputStream) {
    val files = index.lines().filter { it.isNotEmpty() }.associate { line ->
        line.substringAfter("  ") to line.substringBefore("  ")
    }
    check(LIBRARY in files && PIN in files)
    for ((path, digest) in files) {
        val file = File(folder, path)
        check(file.canonicalPath.startsWith(folder.canonicalPath + File.separator))
        val parent = checkNotNull(file.parentFile)
        check(parent.isDirectory || parent.mkdirs())
        val hash = MessageDigest.getInstance("SHA-256")
        FileOutputStream(file).use { output ->
            asset(assetName(path)).use { input ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    hash.update(buffer, 0, n)
                    output.write(buffer, 0, n)
                }
            }
            output.fd.sync()
        }
        check(hash.digest().toHex() == digest) { "The shipped file $path is damaged." }
        if (path == LIBRARY) check(digest == pinned(asset)) { "This is another scriptlet library." }
    }
}

/** The build renames .gz files, because the Android tools would unpack them. */
internal fun assetName(path: String) = if (path.endsWith(".gz")) "$path.dat" else path

private fun pinned(asset: (String) -> InputStream) =
    JSONObject(asset(PIN).use { it.readBytes() }.decodeToString()).getString("library_sha256")

private const val LIBRARY = "ublock/library.json"
private const val PIN = "ublock/pin.json"

internal fun sha256(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes).toHex()

internal fun ByteArray.toHex() = joinToString("") { "%02x".format(it) }
