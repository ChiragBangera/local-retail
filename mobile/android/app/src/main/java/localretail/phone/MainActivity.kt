package localretail.phone

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import localretail.phone.ui.OwnerTheme

class MainActivity : ComponentActivity() {
    private val model: LinkModel by viewModels()

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        PushInbox.tapped(this, intent)?.let(model::openApproval)
    }

    override fun onStart() {
        super.onStart()
        model.visible(true)
    }

    override fun onStop() {
        model.visible(false)
        super.onStop()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        PushInbox.tapped(this, intent)?.let(model::openApproval)
        setContent {
            OwnerTheme {
                OwnerApp(model)
            }
        }
    }
}
