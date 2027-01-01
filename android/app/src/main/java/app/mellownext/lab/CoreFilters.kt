package app.mellownext.lab

import app.mellownext.core.MobileFilters
import app.mellownext.core.Session

/** Passes everything on to the shared core. */
internal class CoreFilters(
    private val session: Session,
    private val rules: MobileFilters,
) : SpaceFilters {
    constructor(
        session: Session,
        folders: FilterFolders,
    ) : this(
        session,
        MobileFilters.open(session, folders.data.path, folders.shipped.path, ios = false),
    )

    override fun prepare(space: String) = rules.prepare(space)

    override fun check(
        space: String,
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    ) = rules.check(space, url, source, top, kind, method)

    override fun active(space: String, top: String) = rules.active(space, top)

    override fun document(space: String, url: String, top: String) = rules.document(space, url, top)

    override fun selectors(
        space: String,
        url: String,
        classes: List<String>,
        ids: List<String>,
    ) = rules.selectors(space, url, classes, ids)

    override fun gecko(space: String) =
        rules.geckoRules(space).let { PortRules(it.sha256, it.path, it.overlay) }

    override fun refuse(base: String) = rules.refuseGecko(base)

    override fun site(space: String, url: String) =
        session.filterSite(space, url)?.let { SiteChoice(it.site, it.host, it.on, it.siteOn, it.hostOn) }

    override fun settings(space: String) = session.filterSettings(space)

    override fun setEnabled(on: Boolean) = session.setFiltering(on)

    override fun setSpace(space: String, on: Boolean?) = session.setSpaceFiltering(space, on)

    override fun setSite(space: String, url: String, exact: Boolean, on: Boolean?) =
        session.setSiteFiltering(space, url, exact, on)

    override fun setList(id: String, on: Boolean) = session.setFilterList(id, on)

    override fun addList(url: String, title: String, trusted: Boolean) =
        session.addFilterList(url, title, trusted)

    override fun removeList(id: String) = session.removeFilterList(id)

    override fun saveRules(space: String, opened: String, text: String) =
        session.saveEditedRules(space, opened, text)

    override fun setRulesTrusted(space: String, on: Boolean) = session.setRulesTrusted(space, on)

    override fun answerCookieLists(hide: Boolean) = session.answerCookieLists(hide)

    override fun update(force: Boolean) = rules.update(force)

    override fun network(metered: Boolean, online: Boolean) = rules.network(metered, online)

    override fun preview(url: String, trusted: Boolean) = rules.preview(url, trusted)

    override fun close() = rules.close()
}
