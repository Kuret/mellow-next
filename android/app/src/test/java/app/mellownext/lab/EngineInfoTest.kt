package app.mellownext.lab

import org.junit.Assert.*
import org.junit.Test

class EngineInfoTest {
    @Test
    fun aLocalFallbackKeepsTheRequestVisibleWithoutClaimingTheTabIsOpen() {
        assertEquals(
            "Opens in Chromium (WebView 158.0.7)\nRequested engine · WebKit",
            tabEngineStatus("WebKit", Engine.Chromium, null, "158.0.7"),
        )
        assertEquals(
            "Opens in GeckoView\nRequested engine · Chromium",
            tabEngineStatus("Chromium", Engine.Gecko, null, null),
        )
    }

    @Test
    fun aLivePageCanDifferFromBothItsSharedChoiceAndItsNextEngine() {
        assertEquals(
            "Using GeckoView 162.0\nRequested engine · WebKit\nOn reload · Chromium",
            tabEngineStatus("WebKit", Engine.Chromium, Engine.Gecko, "162.0"),
        )
        assertEquals(
            "Using Chromium\nOn reload · Gecko",
            tabEngineStatus("Gecko", Engine.Gecko, Engine.Chromium, null),
        )
    }

    @Test
    fun platformDefaultsDoNotReportAnOverride() {
        assertEquals(
            "Using GeckoView 162.0",
            tabEngineStatus("Inherit", Engine.Gecko, Engine.Gecko, "162.0"),
        )
        assertEquals("Chromium", Engine.Chromium.runtimeLabel(null))
    }
}
