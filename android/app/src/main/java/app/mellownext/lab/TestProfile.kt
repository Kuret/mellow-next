package app.mellownext.lab

import java.io.InputStream

// A document provider can return partial reads or omit the file size.
internal fun readTestProfile(input: InputStream): ByteArray {
    val buffer = ByteArray(16384)
    try {
        var count = 0
        while (count < buffer.size) {
            val read = input.read(buffer, count, buffer.size - count)
            if (read < 0) break
            require(read > 0)
            count += read
        }
        require(count in 1 until buffer.size)
        return buffer.copyOf(count)
    } finally {
        buffer.fill(0)
    }
}
