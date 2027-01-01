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
    """{"Ok":{"at":$at,"area":[0,0,65535,65535],"target":{"origin":[1,2],"keys":[${List(7) { "[$control,6]" }.joinToString(",")}],"spot":$at,"within":$at,"state":$state,"flags":$flags,"offset":0,"context":$CONTEXT},"page":[$page,1],"beat":$beat}}"""

/** Both pages have the same around it. Without this, no press is shared. */
private val CONTEXT =
    listOf("text", "pictures", "values", "form", "chosen", "title", "place")
        .joinToString(",", """{"up":0,"scope":0,""", "}") { """"$it":[0,0]""" }

internal fun failed(reason: String) = """{"Err":"$reason"}"""
