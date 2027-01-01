package app.mellownext.lab

/** What the page script answers for the same labelled control in both engines. */
internal fun hit(at: String, flags: Int = 16, state: String = "[0,0]", control: Int = 5) =
    """{"Ok":{"at":$at,"area":[0,0,65535,65535],"target":{"origin":[1,2],"keys":[${List(7) { "[$control,6]" }.joinToString(",")}],"nth":[0,1],"spot":$at,"within":$at,"state":$state,"flags":$flags,"offset":0}}}"""

internal fun failed(reason: String) = """{"Err":"$reason"}"""
