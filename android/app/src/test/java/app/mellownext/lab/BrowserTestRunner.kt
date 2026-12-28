package app.mellownext.lab

import org.junit.runners.model.FrameworkMethod
import org.robolectric.RobolectricTestRunner
import org.robolectric.internal.bytecode.InstrumentationConfiguration

// Each Robolectric sandbox gets a fresh app class loader. The native library
// has one callback table per process, so all sandboxes must share the same
// generated UniFFI handle map with the other JVM tests.
class BrowserTestRunner(testClass: Class<*>) : RobolectricTestRunner(testClass) {
    override fun createClassLoaderConfig(method: FrameworkMethod): InstrumentationConfiguration =
        InstrumentationConfiguration.Builder(super.createClassLoaderConfig(method))
            .doNotAcquirePackage("app.mellownext.core.")
            .doNotAcquirePackage("app.mellownext.release.")
            .build()
}
