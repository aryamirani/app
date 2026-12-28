package chat.estuary.ui.email

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color

/**
 * A mail as it was sent ([html]: a whole page, cleaned by the core), in the system's web view:
 * no scripts, nothing kept, and nothing loaded from the internet unless [pictures] says so (then
 * only pictures). A tapped link goes to [onOpenLink] and never opens in here. [background]: the
 * page's, shown until it's there.
 */
@Composable
expect fun MailPage(
    html: String,
    pictures: Boolean,
    background: Color,
    onOpenLink: (String) -> Unit,
    modifier: Modifier = Modifier,
)
