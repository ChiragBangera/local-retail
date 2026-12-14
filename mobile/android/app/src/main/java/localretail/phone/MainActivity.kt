package localretail.phone

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import localretail.phone.ui.OwnerTheme

class MainActivity : ComponentActivity() {
    private val model: LinkModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            OwnerTheme {
                LinkTestApp(model)
            }
        }
    }
}
