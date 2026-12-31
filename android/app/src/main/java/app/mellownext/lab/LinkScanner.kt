package app.mellownext.lab

import android.Manifest
import android.content.pm.PackageManager
import android.util.Size
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.view.CameraController
import androidx.camera.view.LifecycleCameraController
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.ResultPointCallback
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

// Only the shared parser validates a code. Reading a symbol may bring up the
// address review page but never consents to contacting the relay.
internal fun readLinkQr(
    plane: ByteBuffer,
    width: Int,
    height: Int,
    stride: Int,
    serverChange: Boolean = false,
): String? {
    if (
        width !in 64..4096 ||
            height !in 64..4096 ||
            stride !in width..8192 ||
            plane.remaining() < stride * (height - 1) + width
    )
        return null
    val pixels = ByteArray(width * height)
    return try {
        val rows = plane.duplicate()
        val start = rows.position()
        repeat(height) { y ->
            rows.position(start + y * stride)
            rows.get(pixels, y * width, width)
        }
        val source = PlanarYUVLuminanceSource(pixels, width, height, 0, 0, width, height, false)
        val bitmap = BinaryBitmap(HybridBinarizer(source))
        val reader = QRCodeReader()
        var candidate = false
        val found = ResultPointCallback { candidate = true }
        val text =
            try {
                reader
                    .decode(bitmap, mapOf(DecodeHintType.NEED_RESULT_POINT_CALLBACK to found))
                    .text
            } catch (_: ReaderException) {
                // ZXing can detect the corners but fail to sample a rotated code.
                // Try the opposite scan direction without copying the camera frame.
                if (!candidate) return null
                bitmap.blackMatrix.rotate180()
                reader.decode(bitmap).text
            }
        text.takeIf {
            it.length <= 768 &&
                (if (serverChange) it.startsWith("mellow-server-v1:")
                else
                    it.startsWith("mellow-link-v1:") ||
                        it.startsWith("mellow-setup-v1:") ||
                        it.startsWith("mellow-recovery-v1:")) &&
                it.all { c -> c in '!'..'~' }
        }
    } catch (_: Exception) {
        null
    } finally {
        pixels.fill(0)
    }
}

internal fun scanFrame(image: ImageProxy, serverChange: Boolean = false): String? =
    try {
        val y = image.planes.firstOrNull()
        if (y != null && y.pixelStride == 1)
            readLinkQr(y.buffer, image.width, image.height, y.rowStride, serverChange)
        else null
    } finally {
        image.close()
    }

@Composable
internal fun ScanLinkButton(enabled: Boolean, start: () -> Unit, denied: () -> Unit) {
    val context = LocalContext.current
    val ask =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
            if (enabled) {
                if (allowed) start() else denied()
            }
        }
    TextButton(
        onClick = {
            val name = Manifest.permission.CAMERA
            if (context.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED) start()
            else ask.launch(name)
        },
        enabled = enabled,
    ) {
        Text("Scan code")
    }
}

@Composable
internal fun LinkScanner(
    serverChange: Boolean,
    onCode: (String) -> Unit,
    onStop: () -> Unit,
    unavailable: () -> Unit,
) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val onRead by rememberUpdatedState(onCode)
    val noCamera by rememberUpdatedState(unavailable)
    val view =
        remember(context) {
            PreviewView(context).apply {
                implementationMode = PreviewView.ImplementationMode.COMPATIBLE
                scaleType = PreviewView.ScaleType.FIT_CENTER
            }
        }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        AndroidView(
            factory = { view },
            modifier =
                Modifier.fillMaxWidth().height(262.dp).clip(RoundedCornerShape(14.dp)).semantics {
                    contentDescription = "Scan a Mellow Next code"
                },
        )
        TextButton(onClick = onStop) { Text("Stop scanning") }
    }
    DisposableEffect(owner, view, serverChange) {
        val main = ContextCompat.getMainExecutor(context)
        val worker = Executors.newSingleThreadExecutor()
        val live = AtomicBoolean(true)
        var camera: LifecycleCameraController? = null
        fun failed() {
            if (live.compareAndSet(true, false)) noCamera()
        }
        try {
            val control = LifecycleCameraController(context)
            camera = control
            control.setEnabledUseCases(CameraController.IMAGE_ANALYSIS)
            control.imageAnalysisBackpressureStrategy = ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST
            control.imageAnalysisResolutionSelector =
                ResolutionSelector.Builder()
                    .setResolutionStrategy(
                        ResolutionStrategy(
                            Size(1280, 720),
                            ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                        )
                    )
                    .build()
            control.setImageAnalysisAnalyzer(worker) { frame ->
                if (!live.get()) frame.close()
                else
                    scanFrame(frame, serverChange)?.let { code ->
                        main.execute {
                            if (
                                owner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) &&
                                    live.compareAndSet(true, false)
                            )
                                onRead(code)
                        }
                    }
            }
            view.controller = control
            control.bindToLifecycle(owner)
            val ready = control.initializationFuture
            ready.addListener({ if (runCatching { ready.get() }.isFailure) failed() }, main)
        } catch (_: Exception) {
            failed()
        }
        onDispose {
            live.set(false)
            camera?.clearImageAnalysisAnalyzer()
            view.controller = null
            camera?.unbind()
            worker.shutdown()
        }
    }
}
