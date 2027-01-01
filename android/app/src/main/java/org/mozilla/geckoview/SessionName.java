package org.mozilla.geckoview;

/** The id that Gecko gives a session's window. An extension sees it as the name of that window. */
public final class SessionName {
    private SessionName() {}

    /** Null before open() and after close(). Opening the session again gives it another id. */
    public static String of(final GeckoSession session) {
        return session.isOpen() ? session.getId() : null;
    }
}
