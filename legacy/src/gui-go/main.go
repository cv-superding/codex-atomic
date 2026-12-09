package main

import (
	"embed"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"syscall"
	"time"
)

//go:embed codex-atomic.exe icon.ico
var assets embed.FS

const url = "http://127.0.0.1:14336/"

func portOpen() bool {
	c, err := net.DialTimeout("tcp", "127.0.0.1:14336", 300*time.Millisecond)
	if err != nil { return false }
	c.Close(); return true
}

func findBrowser() string {
	for _, p := range []string{
		os.Getenv("ProgramFiles(x86)") + `\Microsoft\Edge\Application\msedge.exe`,
		os.Getenv("ProgramFiles") + `\Microsoft\Edge\Application\msedge.exe`,
	} {
		if _, err := os.Stat(p); err == nil { return p }
	}
	return ""
}

func main() {
	if !portOpen() {
		dir, err := os.MkdirTemp("", "codex-atomic-")
		if err == nil {
			defer os.RemoveAll(dir)
			exePath := filepath.Join(dir, "codex-atomic.exe")
			b, e := assets.ReadFile("codex-atomic.exe")
				if e == nil {
				e = os.WriteFile(exePath, b, 0755)
						if e == nil {
					cmd := exec.Command(exePath)
					cmd.Env = append(os.Environ(),
						"HTTPS_PROXY=http://127.0.0.1:7897", "HTTP_PROXY=http://127.0.0.1:7897",
						"CODEX_ATOMIC_PORT=14336")
					cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
					e = cmd.Start()
								for i := 0; i < 40 && !portOpen(); i++ { time.Sleep(250 * time.Millisecond) }
							}
			}
		}
	}

	browser := findBrowser()
	if browser != "" {
		cmd := exec.Command(browser, "--app="+url, "--window-size=1180,860", "--disable-features=Translate")
		cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
		cmd.Start()
	}
}

func fileExists(p string) bool { _, e := os.Stat(p); return e == nil }
