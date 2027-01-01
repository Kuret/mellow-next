"""Package the optional password helper only for local desktop tests."""


def reject_distribution(names):
    for name in names:
        leaf = name.replace("\\", "/").rsplit("/", 1)[-1].casefold().rstrip(". ")
        if leaf in {"mellow-passwords", "mellow-passwords.exe"}:
            raise ValueError("mellow-passwords is for local testing only.")
