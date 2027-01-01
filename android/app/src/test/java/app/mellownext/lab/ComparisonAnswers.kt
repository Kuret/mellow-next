package app.mellownext.lab

/**
 * What the page script answers for the same labelled, ordinary field in both engines. `page` marks the
 * document and `beat` counts the keys it has handled.
 */
internal fun hit(
    at: String,
    flags: Int = 272,
    state: String = "[0,0]",
    control: Int = 5,
    page: Int = 1,
    beat: Int = 0,
) =
    """{"Ok":{"at":$at,"area":[0,0,65535,65535],"target":{"origin":[1,2],"keys":[${List(7) { "[$control,6]" }.joinToString(",")}],"spot":$at,"within":$at,"state":$state,"flags":$flags,"offset":0},"page":[$page,1],"beat":$beat}}"""

internal fun failed(reason: String) = """{"Err":"$reason"}"""
