package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.flow.MutableStateFlow

/** The shared blocker as the screens and engines see it, without a core or a list. */
internal open class TestFilters(
    var blocks: (url: String, top: String) -> Boolean = { _, _ -> false },
    var stops: (url: String) -> Boolean = { false },
) : SpaceFilters {
    val calls = mutableListOf<String>()
    var ready = true
    var closed = false
    var all = true
    var spaceOn: Boolean? = null
    val sites = linkedMapOf<Pair<String, Boolean>, Boolean>()
    /** The entries that an isolated or protected Space made itself. */
    val own = mutableSetOf<Pair<String, Boolean>>()
    var rules = ""
    var trusted = false
    var cookies = false
    var lists = listOf<FilterList>()
    var errors = listOf<RuleError>()
    var offer: () -> FilterPreview = { error("No list") }
    var network: Pair<Boolean, Boolean>? = null

    private fun host(url: String) = webAddress(url)?.host.orEmpty().substringBefore(':')

    private fun domain(host: String) =
        if (host.any { it.isLetter() }) host.split('.').takeLast(2).joinToString(".") else host

    override fun prepare(space: String) = ready

    override fun active(space: String, top: String) = site(space, top)?.on ?: true

    override fun check(
        space: String,
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    ): MobileVerdict =
        when {
            kind == "document" -> if (stops(url)) MobileVerdict.Stop else MobileVerdict.Allow
            active(space, top) && blocks(url, top) -> MobileVerdict.Block
            else -> MobileVerdict.Allow
        }

    override fun document(space: String, url: String, top: String) = MobileDocument("", "", false)

    override fun selectors(
        space: String,
        url: String,
        classes: List<String>,
        ids: List<String>,
    ): List<String> = emptyList()

    override fun gecko(space: String) =
        PortRules("0".repeat(64), "rules", """{"enabled":$all,"rules":"$rules"}""")

    override fun refuse(base: String) {
        calls += "refuse"
    }

    override fun site(space: String, url: String): SiteChoice? {
        val host = host(url).ifEmpty {
            return null
        }
        val domain = domain(host)
        val whole = sites[domain to false]
        val exact = sites[host to true]
        return SiteChoice(
            domain,
            host.takeIf { it != domain },
            exact ?: whole ?: spaceOn ?: all,
            whole,
            exact,
        )
    }

    override fun settings(space: String) =
        FilterSettings(
            all,
            spaceOn,
            lists,
            sites.map { (key, on) -> FilterSite(key.first, key.second, on, key in own) },
            rules,
            trusted,
            cookies,
        )

    override fun setEnabled(on: Boolean) {
        calls += "all $on"
        all = on
    }

    override fun setSpace(space: String, on: Boolean?) {
        calls += "space $on"
        spaceOn = on
    }

    override fun setSite(space: String, url: String, exact: Boolean, on: Boolean?) {
        val host = host(url).let { if (exact) it else domain(it) }
        calls += "site $host $exact $on"
        if (on == null) sites.remove(host to exact) else sites[host to exact] = on
    }

    override fun setList(id: String, on: Boolean) {
        calls += "list $id $on"
        lists = lists.map { if (it.id == id) it.copy(on = on) else it }
    }

    override fun addList(url: String, title: String, trusted: Boolean) {
        calls += "add $url $title $trusted"
    }

    override fun removeList(id: String) {
        calls += "remove $id"
        lists = lists.filter { it.id != id }
    }

    override fun saveRules(space: String, opened: String, text: String): List<RuleError> {
        calls += "rules"
        val wrong = errors.map { it.line.toInt() - 1 }.toSet()
        rules = text.lines().filterIndexed { i, _ -> i !in wrong }.joinToString("\n")
        return errors
    }

    override fun setRulesTrusted(space: String, on: Boolean) {
        calls += "trusted $on"
        trusted = on
    }

    override fun answerCookieLists(hide: Boolean) {
        calls += "cookies $hide"
        cookies = false
    }

    override fun update(force: Boolean) {
        calls += "update $force"
    }

    override fun network(metered: Boolean, online: Boolean) {
        network = metered to online
    }

    override fun preview(url: String, trusted: Boolean) = offer()

    override fun close() {
        closed = true
    }
}

internal fun SpaceFilters.opened() = MutableStateFlow<FilterState>(FilterState.Open(this))

/** Lets every page load, and blocks the paths that the local test pages use for ads. */
internal fun openFilter(rules: SpaceFilters = TestFilters({ url, _ -> "/ads/" in url })) =
    PageFilter(rules.opened())
