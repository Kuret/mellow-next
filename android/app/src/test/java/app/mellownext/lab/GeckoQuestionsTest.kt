package app.mellownext.lab

import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class GeckoQuestionsTest {
    @Test
    fun callerMustBeAnExactLocalizedGeckoHeading() {
        val headings = GeckoHeadings(ApplicationProvider.getApplicationContext())
        val origin = "https://water.example"
        assertTrue(headings.matches("The page at $origin says:", origin))
        assertTrue(headings.matches("De pagina op $origin meldt:", origin))
        for (wrong in
            listOf(
                "https://water.example.evil.test",
                "http://water.example",
                "$origin:8443",
                "$origin/path",
                "$origin@evil.example",
            )) assertFalse(headings.matches("The page at $wrong says:", origin))
        assertFalse(headings.matches("This page says:", origin))
        assertFalse(headings.matches(null, origin))
        assertFalse(headings.matches("The page at $origin says: believe me", origin))
        assertFalse(headings.matches(origin, origin))
    }
}
