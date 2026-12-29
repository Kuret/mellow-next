"""Local input fixtures. CSS verifies the test strings without reading fields in script."""

PRACTICE = """<!doctype html>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; form-action 'none'">
<title>Field notebook</title>
<style>
body { margin: 0; background: #4979bc; font: 16px system-ui; color: white }
body:has(input:valid) { background: #9162c3 }
body:has(#name:valid):has(#sample:valid) { background: #25ac82 }
body:has(#name:valid):has(#sample:valid):has(#notes:valid) { background: #8251ab }
main { width: 310px; max-width: 90%; margin: 26vh auto }
input, textarea { font: inherit; margin: 6px 0 15px; padding: 9px; width: 90%; display: block }
</style>
<main>
<h2>Field notebook</h2>
<p>Practice fields for made-up details only.</p>
<label>Sample name<input autofocus id="name" required autocomplete="off" pattern="moorhen"></label>
<label>Sample code<input id="sample" required autocomplete="off" type="password" pattern="river5"></label>
<label>Notes<textarea id="notes" autocomplete="off" required></textarea></label>
</main>"""

CHANGED = """<!doctype html>
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; form-action 'none'">
<title>Another notebook</title>
<style>body { background:#8251ab }
body:has(input:valid){ background:#25ac82 }
input { margin: 30vh 20%; padding: 10px }</style>
<label>Notes<input autofocus required autocomplete="off"></label>"""
