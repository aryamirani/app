package chat.estuary.ui.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.app.LocalApp
import chat.estuary.core.Account
import chat.estuary.core.CoreState
import chat.estuary.core.NetworkKind
import chat.estuary.prefs.AppPrefs
import chat.estuary.prefs.AppPrefsStore
import chat.estuary.prefs.LinkRoute
import chat.estuary.resources.*
import chat.estuary.ui.common.AppPopup
import chat.estuary.ui.common.accountName
import chat.estuary.ui.common.title
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** The networks with links whose account can be asked about: those with several of [accounts]. */
internal fun linkNetworks(accounts: List<Account>): List<NetworkKind> =
    listOf(NetworkKind.MATRIX, NetworkKind.WHATS_APP).filter { network -> accounts.count { it.network == network } > 1 }

internal fun linkAccountsTitle(network: NetworkKind): StringResource =
    if (network == NetworkKind.MATRIX) Res.string.prefs_link_accounts_matrix else Res.string.prefs_link_accounts_whatsapp

/** Which account opens Matrix links, and which one WhatsApp's, where there are several ([AppPrefs.linkAccounts]). */
@Composable
internal fun LinkAccountRows(prefs: AppPrefs, store: AppPrefsStore) {
    val state by LocalApp.current.core.state.collectAsStateWithLifecycle()
    val accounts = (state as? CoreState.Running)?.accounts.orEmpty()
    var choosing by remember { mutableStateOf<NetworkKind?>(null) }
    linkNetworks(accounts).forEach { network ->
        val title = stringResource(linkAccountsTitle(network))
        val chosen = routes(accounts, network).count { route -> openerOf(route, prefs, accounts) != null }
        ListItem(
            supportingContent = {
                Text(
                    if (chosen == 0) {
                        stringResource(Res.string.prefs_link_accounts_ask)
                    } else {
                        pluralStringResource(Res.plurals.prefs_link_accounts_chosen, chosen, chosen)
                    },
                )
            },
            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            modifier = Modifier.foundSetting(title).clickable { choosing = network },
        ) { Text(title) }
    }
    choosing?.let { network -> LinkAccountsSheet(network, accounts, prefs, store) { choosing = null } }
}

@Composable
private fun LinkAccountsSheet(network: NetworkKind, accounts: List<Account>, prefs: AppPrefs, store: AppPrefsStore, onDismiss: () -> Unit) {
    val ask = stringResource(Res.string.prefs_link_accounts_ask)
    AppPopup(onDismissRequest = onDismiss, scrollable = true) {
        Column(Modifier.padding(bottom = 16.dp)) {
            Text(
                stringResource(linkAccountsTitle(network)),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
            )
            Text(
                stringResource(Res.string.prefs_link_accounts_from),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 24.dp).padding(bottom = 8.dp),
            )
            routes(accounts, network).forEach { route ->
                val from = accounts.firstOrNull { it.id == route.from }
                ChoiceRow(
                    title = from?.let { accountName(it) } ?: stringResource(Res.string.prefs_link_accounts_apps),
                    summary = from?.let { stringResource(it.network.title) } ?: stringResource(Res.string.prefs_link_accounts_apps_summary),
                    options = listOf(null) + accounts.filter { it.network == network },
                    selected = openerOf(route, prefs, accounts),
                    label = { account -> account?.let { accountName(it) } ?: ask },
                    onSelect = { account ->
                        store.update {
                            it.copy(linkAccounts = if (account == null) it.linkAccounts - route else it.linkAccounts + (route to account.id))
                        }
                    },
                )
            }
        }
    }
}

/** Where links of [network] can come from: each account's chats, and outside of them. */
private fun routes(accounts: List<Account>, network: NetworkKind): List<LinkRoute> =
    accounts.map { LinkRoute(it.id, network) } + LinkRoute(null, network)

/** The account that opens [route]'s links without asking, if the user chose one that's still here. */
private fun openerOf(route: LinkRoute, prefs: AppPrefs, accounts: List<Account>): Account? =
    prefs.linkAccounts[route]?.let { id -> accounts.firstOrNull { it.id == id && it.network == route.network } }
