package chat.estuary.ui.email

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EmailPerson
import chat.estuary.core.EmailRecipients
import chat.estuary.core.NetworkKind
import chat.estuary.core.PersonResult
import chat.estuary.core.userMessage
import chat.estuary.platform.toast
import chat.estuary.resources.*
import chat.estuary.ui.common.AppPopup
import chat.estuary.ui.common.InitialsAvatar
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** What someone is called: their name, or their address. */
val EmailPerson.shownName: String get() = name?.takeIf { it.isNotBlank() } ?: address

/** "Asha Rao <asha@example.org>", or only the address (or the name, for the user: [mailUser]). */
val EmailPerson.nameAndAddress: String
    get() = if (shownName == address || address.isEmpty()) shownName else "$shownName <$address>"

/** The people named in a line with room for a few, and how many more there are. */
data class NamedPeople(val names: String, val more: Int)

/** Up to three people are all named; of more, the first two are, and the rest counted. */
fun namedPeople(people: List<EmailPerson>): NamedPeople {
    val named = if (people.size <= 3) people else people.take(2)
    return NamedPeople(named.joinToString(", ") { it.shownName }, people.size - named.size)
}

@Composable
private fun namesText(people: List<EmailPerson>): String {
    val (names, more) = namedPeople(people)
    return if (more == 0) names else pluralStringResource(Res.plurals.email_and_more, more, names, more)
}

/** The user among a mail's people, by no address: "you". */
@Composable
fun mailUser(): EmailPerson = EmailPerson("", stringResource(Res.string.email_you))

/**
 * Who an email chat is with ("Asha, Ravi and 3 more"), as its title is its subject; `null` on other
 * networks and until it's known. [latest] changes with the chat's mails.
 */
@Composable
fun mailPeopleText(chat: ChatRef, latest: Any?): String? {
    if (chat.network != NetworkKind.EMAIL) return null
    val app = LocalApp.current
    val people by produceState(emptyList<EmailPerson>(), chat, latest) {
        value = try {
            app.core.get().chatMembers(chat).filterNot { it.isOwn }.map { EmailPerson(it.userId, it.name) }
        } catch (_: CoreException) {
            value
        }
    }
    return if (people.isEmpty()) null else namesText(people)
}

/** "To Asha, Ravi and 3 more · Cc Mira · Bcc Dev". */
@Composable
fun recipientsText(to: List<EmailPerson>, cc: List<EmailPerson>, bcc: List<EmailPerson>): String = listOfNotNull(
    if (to.isEmpty()) null else stringResource(Res.string.email_to_line, namesText(to)),
    if (cc.isEmpty()) null else stringResource(Res.string.email_cc_line, namesText(cc)),
    if (bcc.isEmpty()) null else stringResource(Res.string.email_bcc_line, namesText(bcc)),
).joinToString(" · ")

/**
 * Above the message box: who the next mail goes to, and that mail isn't end-to-end encrypted;
 * tapping it changes the people. [replyTo]: the mail being answered, if one was chosen. [latest]
 * changes with the chat's messages, since replies go to everyone on the latest one.
 */
@Composable
fun RecipientsBar(chat: ChatRef, replyTo: String?, latest: Any?, modifier: Modifier = Modifier) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    var recipients by remember(chat) { mutableStateOf<EmailRecipients?>(null) }
    var changes by remember(chat) { mutableIntStateOf(0) }
    var editing by remember { mutableStateOf(false) }
    LaunchedEffect(chat, replyTo, latest, changes) {
        try {
            recipients = app.core.get().emailRecipients(chat, replyTo)
        } catch (_: CoreException) {
            // As before: the chat was closed or merged into another, and is about to update.
        }
    }
    val shown = recipients ?: return
    fun choose(people: EmailRecipients?) {
        editing = false
        scope.launch {
            try {
                app.core.get().setEmailRecipients(chat, people)
            } catch (e: CoreException) {
                app.platform.toast(e.userMessage(), long = true)
            }
            changes++
        }
    }
    if (editing) {
        RecipientsSheet(chat.accountId, shown, onDismiss = { editing = false }, onChoose = ::choose)
    }
    val nobody = shown.everyone.isEmpty()
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .clickable(onClickLabel = stringResource(Res.string.email_recipients_title)) { editing = true }
            .padding(horizontal = 12.dp, vertical = 4.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                if (nobody) stringResource(Res.string.email_to_nobody) else recipientsText(shown.to, shown.cc, shown.bcc),
                style = MaterialTheme.typography.labelLarge,
                color = if (nobody) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                stringResource(Res.string.email_not_encrypted),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(
            Icons.Default.Edit,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(start = 8.dp).size(18.dp),
        )
    }
}

@Composable
private fun RecipientsSheet(
    accountId: String,
    current: EmailRecipients,
    onDismiss: () -> Unit,
    onChoose: (EmailRecipients?) -> Unit,
) {
    val edit = remember { RecipientsEdit(current) }
    AppPopup(onDismissRequest = onDismiss, scrollable = true) {
        Column(
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp),
        ) {
            Text(stringResource(Res.string.email_recipients_title), style = MaterialTheme.typography.titleLarge)
            Text(
                stringResource(Res.string.email_recipients_hint),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            RecipientsEditor(accountId, edit)
            Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) {
                if (current.isCustom) {
                    TextButton(onClick = { onChoose(null) }) { Text(stringResource(Res.string.email_recipients_everyone)) }
                    Spacer(Modifier.weight(1f))
                }
                TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) }
                TextButton(
                    onClick = {
                        when {
                            !edit.addTyped() -> Unit
                            edit.people == current -> onDismiss()
                            else -> onChoose(edit.people.copy(isCustom = true))
                        }
                    },
                    enabled = edit.hasAnyone,
                ) { Text(stringResource(Res.string.action_done)) }
            }
        }
    }
}

/** How someone gets a mail: who's in Bcc is hidden from the others. */
enum class MailField(val label: StringResource) {
    To(Res.string.email_to),
    Cc(Res.string.email_cc),
    Bcc(Res.string.email_bcc),
}

val EmailRecipients.everyone: List<EmailPerson> get() = to + cc + bcc

fun EmailRecipients.of(field: MailField): List<EmailPerson> = when (field) {
    MailField.To -> to
    MailField.Cc -> cc
    MailField.Bcc -> bcc
}

/** With [person] in [field], unless they get the mail already. */
fun EmailRecipients.adding(person: EmailPerson, field: MailField = MailField.To): EmailRecipients = when {
    everyone.any { it.address.equals(person.address, ignoreCase = true) } -> this
    field == MailField.To -> copy(to = to + person)
    field == MailField.Cc -> copy(cc = cc + person)
    else -> copy(bcc = bcc + person)
}

fun EmailRecipients.removing(person: EmailPerson): EmailRecipients = copy(to = to - person, cc = cc - person, bcc = bcc - person)

/** Moves [person] to [field]. */
fun EmailRecipients.moving(person: EmailPerson, field: MailField): EmailRecipients =
    if (person in of(field)) this else removing(person).adding(person, field)

/** What a [RecipientsEditor] changes: the people so far, and the address being typed. */
@Stable
class RecipientsEdit(start: EmailRecipients) {
    var people by mutableStateOf(start)
    var typed by mutableStateOf("")
        private set

    /** Where whoever is added next goes. */
    var field by mutableStateOf(MailField.To)

    /** What's typed was to be added, and isn't an address. */
    var isInvalid by mutableStateOf(false)
        private set

    /** There's someone to write to, or about to be. */
    val hasAnyone: Boolean get() = people.everyone.isNotEmpty() || typed.isNotBlank()

    fun type(text: String) {
        typed = text
        isInvalid = false
        // As other mail apps have it: a comma or a semicolon ends an address.
        if (text.endsWith(',') || text.endsWith(';')) { val _ = addTyped() }
    }

    fun add(person: EmailPerson) {
        people = people.adding(person, field)
        typed = ""
        isInvalid = false
    }

    /**
     * Adds the address being typed, also when the user is done without having added it: it
     * mustn't be left out unnoticed. `false` if it isn't one; with nothing typed there's nothing to do.
     */
    fun addTyped(): Boolean {
        val address = typed.trim().trimEnd(',', ';')
        when {
            address.isEmpty() -> typed = ""
            looksLikeAddress(address) -> add(EmailPerson(address))
            else -> isInvalid = true
        }
        return !isInvalid
    }
}

/**
 * The people in To, Cc and Bcc, each to be removed or moved to another, and a field to add more:
 * people the account has mail with are suggested, any other address can be typed. Not a lazy
 * list, so it fits inside a scrolling form.
 */
@Composable
fun RecipientsEditor(accountId: String, edit: RecipientsEdit, modifier: Modifier = Modifier) {
    val app = LocalApp.current
    val typed = edit.typed
    var found by remember { mutableStateOf<List<PersonResult>>(emptyList()) }
    val everyone = edit.people.everyone
    LaunchedEffect(typed, accountId) {
        val query = typed.trim()
        if (query.length < 2) {
            found = emptyList()
            return@LaunchedEffect
        }
        delay(150)
        // Only this account is asked: other networks' servers have no business with who a mail is for.
        found = try {
            app.core.get().searchPeople(query, accountId).take(MAX_SUGGESTIONS)
        } catch (_: CoreException) {
            emptyList()
        }
    }
    Column(modifier) {
        MailField.entries.forEach { PeopleRows(it, accountId, edit) }
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(top = 8.dp),
        ) {
            Text(
                stringResource(Res.string.email_recipient_add_to),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            MailField.entries.forEach { field ->
                FilterChip(
                    selected = edit.field == field,
                    onClick = { edit.field = field },
                    label = { Text(stringResource(field.label)) },
                )
            }
        }
        if (edit.field == MailField.Bcc && edit.people.bcc.isEmpty()) BccHint()
        OutlinedTextField(
            value = typed,
            onValueChange = edit::type,
            label = { Text(stringResource(Res.string.email_recipient_add)) },
            isError = edit.isInvalid,
            supportingText = if (edit.isInvalid) ({ Text(stringResource(Res.string.email_recipient_invalid)) }) else null,
            singleLine = true,
            trailingIcon = {
                if (typed.isNotBlank()) {
                    IconButton(onClick = { val _ = edit.addTyped() }) { Icon(Icons.Default.Add, stringResource(Res.string.email_recipient_add)) }
                }
            },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { val _ = edit.addTyped() }),
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
        )
        found.filter { person -> everyone.none { it.address.equals(person.address, ignoreCase = true) } }.forEach { person ->
            key(person.address) {
                PersonLine(
                    EmailPerson(person.address, person.displayName),
                    accountId,
                    Modifier.clickable { edit.add(EmailPerson(person.address, person.displayName)) },
                )
            }
        }
    }
}

@Composable
private fun BccHint() {
    Text(
        stringResource(Res.string.email_bcc_hint),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun PeopleRows(field: MailField, accountId: String, edit: RecipientsEdit) {
    val people = edit.people.of(field)
    if (people.isEmpty()) return
    Text(
        stringResource(field.label),
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 8.dp),
    )
    if (field == MailField.Bcc) BccHint()
    people.forEach { person ->
        key(person.address) {
            PersonLine(person, accountId) {
                FieldMenu(person, field, onMove = { edit.people = edit.people.moving(person, it) })
                IconButton(onClick = { edit.people = edit.people.removing(person) }) {
                    Icon(Icons.Default.Close, stringResource(Res.string.email_recipient_remove, person.shownName))
                }
            }
        }
    }
}

/** "To ▾": moves [person] to another field. */
@Composable
private fun FieldMenu(person: EmailPerson, field: MailField, onMove: (MailField) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        TextButton(onClick = { open = true }) {
            Text(stringResource(field.label))
            Icon(Icons.Default.ArrowDropDown, stringResource(Res.string.email_recipient_move, person.shownName))
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            MailField.entries.forEach { other ->
                DropdownMenuItem(
                    text = { Text(stringResource(other.label)) },
                    trailingIcon = { if (other == field) Icon(Icons.Default.Check, contentDescription = null) },
                    onClick = {
                        open = false
                        onMove(other)
                    },
                )
            }
        }
    }
}

@Composable
private fun PersonLine(person: EmailPerson, accountId: String, modifier: Modifier = Modifier, actions: @Composable () -> Unit = {}) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        InitialsAvatar(person.shownName, person.address, size = 36.dp, accountId = accountId)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(person.shownName, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (person.shownName != person.address) {
                Text(
                    person.address,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        actions()
    }
}

private const val MAX_SUGGESTIONS = 6
