from pathlib import Path

root = Path(__file__).parent
server = (root / "server.mjs").read_text(encoding="utf-8")
ui = (root / "ui" / "index.html").read_text(encoding="utf-8")

# Inline the UI HTML as a JS string constant so the compiled exe has no external file dependency.
ui_js = ui.replace("\\", "\\\\").replace("`", "\\`").replace("${", "\\${")

old_path = 'const UI_HTML_PATH = path.join(HERE, "ui", "index.html")'
new_path = f'const UI_HTML = `{ui_js}`'
assert old_path in server, "UI_HTML_PATH declaration not found"
server = server.replace(old_path, new_path)

old_read = 'let html = fs.readFileSync(UI_HTML_PATH, "utf8")'
new_read = 'let html = UI_HTML'
assert old_read in server, "readFileSync call not found"
server = server.replace(old_read, new_read)

# Make the standalone launch guard work when compiled (argv[1] is the exe itself).
old_guard = 'if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {'
new_guard = 'if (true) {'
assert old_guard in server, "standalone guard not found"
server = server.replace(old_guard, new_guard)

out = root / "standalone.mjs"
out.write_text(server, encoding="utf-8")
print(f"wrote {out} ({len(server.splitlines())} lines, UI inlined {len(ui)} bytes)")
