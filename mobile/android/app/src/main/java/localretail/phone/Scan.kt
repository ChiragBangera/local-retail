package localretail.phone

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.compose.CameraXViewfinder
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.SurfaceRequest
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executors
import kotlinx.coroutines.awaitCancellation
import localretail.phone.ui.ActionButton
import localretail.phone.ui.ActionIcon
import localretail.phone.ui.IconTile
import localretail.phone.ui.StatusLabel
import localretail.phone.ui.colours

/**
 * The camera, reading the shop PC's code. Only a code that starts the way a shop PC's
 * invitation does is taken; anything else in view is ignored. The camera is asked for only
 * here, and a phone that says no can paste the code instead.
 */
@Composable
fun ScanScreen(onCode: (String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    var allowed by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    var refused by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        allowed = ok
        refused = !ok
    }
    LaunchedEffect(Unit) { if (!allowed) ask.launch(Manifest.permission.CAMERA) }
    // Back from the phone's settings with the camera now allowed.
    LifecycleResumeEffect(Unit) {
        if (!allowed && ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            allowed = true
            refused = false
        }
        onPauseOrDispose {}
    }
    // After two refusals Android no longer asks, so the button opens the app's settings instead.
    val canAsk = (context as? Activity)?.shouldShowRequestPermissionRationale(Manifest.permission.CAMERA) == true

    Box(Modifier.fillMaxSize().background(if (allowed) Color.Black else Color.Transparent)) {
        if (allowed) Camera(onCode)
        Column(
            Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().then(if (refused) Modifier.verticalScroll(rememberScrollState()) else Modifier).padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(Modifier.fillMaxWidth()) {
                ActionIcon(onClose, R.drawable.ic_x, "Close", colours.surface, colours.textPrimary, size = 52.dp)
            }
            Spacer(Modifier.weight(1f))
            if (allowed) {
                // Where to hold the code: a frame only, the camera finds the code by itself.
                Box(
                    Modifier.fillMaxWidth(0.78f).aspectRatio(1f)
                        .border(BorderStroke(4.dp, Color.White.copy(alpha = 0.9f)), MaterialTheme.shapes.large),
                )
                Spacer(Modifier.height(28.dp))
                StatusLabel(R.drawable.ic_monitor, "Point at the PC's code", colours.surface, colours.textPrimary)
            } else if (refused) {
                IconTile(R.drawable.ic_camera_off, colours.surface, colours.textSecondary)
                Spacer(Modifier.height(40.dp))
                Text("Camera is off", style = MaterialTheme.typography.headlineMedium, textAlign = TextAlign.Center)
            }
            Spacer(Modifier.weight(1f))
            Column(verticalArrangement = Arrangement.spacedBy(16.dp), modifier = Modifier.fillMaxWidth()) {
                if (refused) {
                    ActionButton(
                        onClick = {
                            if (canAsk) {
                                ask.launch(Manifest.permission.CAMERA)
                            } else {
                                context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
                            }
                        },
                        color = colours.accent,
                        contentColor = colours.onAccent,
                        modifier = Modifier.fillMaxWidth(),
                        icon = R.drawable.ic_scan_qr_code,
                    ) { Text(if (canAsk) "Allow camera" else "Open settings") }
                }
                ActionButton(onClose, colours.surface, colours.textPrimary, Modifier.fillMaxWidth(), icon = R.drawable.ic_clipboard_paste, height = 56.dp) {
                    Text("Back to codes")
                }
            }
        }
    }
}

@Composable
private fun Camera(onCode: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    var request by remember { mutableStateOf<SurfaceRequest?>(null) }
    val reader = remember { Executors.newSingleThreadExecutor() }
    DisposableEffect(Unit) { onDispose { reader.shutdown() } }
    LaunchedEffect(owner) {
        val provider = ProcessCameraProvider.awaitInstance(context)
        val preview = Preview.Builder().build().apply { setSurfaceProvider { request = it } }
        val analysis = ImageAnalysis.Builder().setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST).build()
        var done = false
        analysis.setAnalyzer(reader) { image ->
            val text = image.use { read(it) }
            if (!done && text != null && text.startsWith("LR1.")) {
                done = true
                ContextCompat.getMainExecutor(context).execute { onCode(text) }
            }
        }
        provider.unbindAll()
        provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
        try {
            awaitCancellation()
        } finally {
            provider.unbindAll()
        }
    }
    request?.let { CameraXViewfinder(surfaceRequest = it, modifier = Modifier.fillMaxSize()) }
}

private val hints = mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE), DecodeHintType.TRY_HARDER to true)

/** The QR code's text in one camera frame, from its brightness plane, if there is one. */
private fun read(image: ImageProxy): String? {
    val plane = image.planes[0]
    val bytes = ByteArray(plane.buffer.remaining()).also { plane.buffer.get(it) }
    val source = PlanarYUVLuminanceSource(bytes, plane.rowStride, image.height, 0, 0, image.width, image.height, false)
    return try {
        QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), hints).text
    } catch (_: ReaderException) {
        null
    }
}
