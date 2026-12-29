package chat.estuary.ui.email

import chat.estuary.core.EmailPerson
import chat.estuary.core.EmailRecipients
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RecipientsTest {
    private val asha = EmailPerson("asha@example.org", "Asha")
    private val ravi = EmailPerson("ravi@example.org", "Ravi")
    private val mira = EmailPerson("mira@example.org")
    private val dev = EmailPerson("dev@example.org", " ")

    @Test
    fun namesUpToThreePeopleAndCountsTheRest() {
        assertEquals(NamedPeople("", 0), namedPeople(emptyList()))
        assertEquals(NamedPeople("Asha, Ravi, mira@example.org", 0), namedPeople(listOf(asha, ravi, mira)))
        // Never "and 1 more", which would take the place of the name.
        assertEquals(NamedPeople("Asha, Ravi", 2), namedPeople(listOf(asha, ravi, mira, dev)))
    }

    @Test
    fun peopleWithoutANameAreCalledByTheirAddress() {
        assertEquals("mira@example.org", mira.shownName)
        assertEquals("dev@example.org", dev.shownName)
    }

    @Test
    fun aPersonIsOnAMailOnce() {
        val mail = EmailRecipients(to = listOf(asha), cc = listOf(ravi))
        assertEquals(mail, mail.adding(EmailPerson("RAVI@example.org")))
        assertEquals(listOf(asha, mira), mail.adding(mira).to)
    }

    @Test
    fun peopleMoveBetweenToCcAndBcc() {
        val mail = EmailRecipients(to = listOf(asha, ravi), cc = emptyList())
        val moved = mail.moving(ravi, MailField.Cc)
        assertEquals(listOf(asha), moved.to)
        assertEquals(listOf(ravi), moved.cc)
        val hidden = moved.moving(ravi, MailField.Bcc)
        assertEquals(emptyList<EmailPerson>(), hidden.cc)
        assertEquals(listOf(ravi), hidden.bcc)
        assertEquals(listOf(asha, ravi), hidden.everyone)
        assertEquals(mail, hidden.moving(ravi, MailField.To))
        assertEquals(mail, mail.moving(ravi, MailField.To))
        assertEquals(emptyList<EmailPerson>(), hidden.removing(ravi).bcc)
    }

    @Test
    fun aTypedAddressGoesWhereTheUserSaid() {
        val edit = RecipientsEdit(EmailRecipients(to = listOf(asha)))
        edit.field = MailField.Bcc
        edit.type("mira@example.org,")
        assertEquals(listOf(asha), edit.people.to)
        assertEquals(listOf(mira), edit.people.bcc)
        // Hidden or not, nobody gets it twice.
        edit.field = MailField.Cc
        edit.type("MIRA@example.org,")
        assertEquals(listOf(mira), edit.people.bcc)
        assertTrue(edit.people.cc.isEmpty())
    }

    @Test
    fun showsTheAddressBesideAName() {
        assertEquals("Asha <asha@example.org>", asha.nameAndAddress)
        assertEquals("mira@example.org", mira.nameAndAddress)
        assertEquals("you", EmailPerson("", "you").nameAndAddress)
    }

    @Test
    fun aTypedAddressIsNeverLeftOutUnnoticed() {
        val edit = RecipientsEdit(EmailRecipients(to = listOf(asha)))
        assertTrue("nothing typed", edit.addTyped())
        assertEquals(listOf(asha), edit.people.to)
        edit.type("mira@example.org")
        assertTrue(edit.addTyped())
        assertEquals(listOf(asha, mira), edit.people.to)
        assertEquals("", edit.typed)
        // Something else stays there, marked as wrong.
        edit.type("ravi")
        assertFalse(edit.addTyped())
        assertTrue(edit.isInvalid)
        assertEquals("ravi", edit.typed)
        // A comma ends an address.
        edit.type("ravi@example.org,")
        assertFalse(edit.isInvalid)
        assertEquals("ravi@example.org", edit.people.to.last().address)
    }

    @Test
    fun tellsAddressesFromOtherText() {
        assertTrue(looksLikeAddress(" asha.rao+lists@mail.example.org "))
        assertFalse(looksLikeAddress("asha"))
        assertFalse(looksLikeAddress("@asha:example.org"))
        assertFalse(looksLikeAddress("asha@"))
        assertFalse(looksLikeAddress("asha rao@example.org"))
    }

    @Test
    fun readsMailLinks() {
        assertEquals(MailLink("asha@example.org", "Hi"), mailLink("mailto:asha@example.org?subject=Hi"))
        assertEquals(MailLink("asha@example.org"), mailLink("MAILTO:asha%40example.org,ravi@example.org"))
        assertEquals("Trip & more", mailLink("mailto:asha@example.org?cc=x@example.org&Subject=Trip%20%26%0D%0Amore")?.subject)
        assertNull(mailLink("https://example.org/mailto:asha@example.org"))
        assertNull(mailLink("mailto:?subject=Hi"))
    }
}
