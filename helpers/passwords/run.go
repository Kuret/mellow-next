//go:build (desktop && !fake) || (fake && !desktop)

package main

import (
	"fmt"
	"os"
	"runtime/debug"
)

func main() {
	debug.SetTraceback("none")
	if len(os.Args) == 2 && os.Args[1] == "--version" {
		fmt.Println(version)
		return
	}
	if len(os.Args) != 1 {
		return
	}
	serve(os.Stdin, os.Stdout, newBackend())
}
