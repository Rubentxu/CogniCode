// Fixture for CGH-278: a Go CLI dispatcher whose command table holds
// functions as values, plus a direct-call dispatcher as contrast.
//
// Root cause this fixture pins (IkasForge, cmd/ikasforge/main.go): the
// handlers are registered as bare identifiers in composite literals
// (`{[]string{"start"}, cmdStart}`) and invoked through a function-typed
// struct field (`return c.run(args[1:])`). No call expression in `run`
// names a handler, and no registration is a call, so the call graph has
// no edge from the dispatcher to a handler and none from the table to a
// handler: tracing `run` callees lists only the direct calls it writes
// (`usage`). The same handlers reached by a direct call from
// `directDispatch` DO appear as edges. The graph resolves call names
// without types, so it cannot follow a function value to the functions
// stored in it; that analysis does not exist yet and the `trace` goal
// says so in its declared limitations.
package main

func main() { run(nil) }

// cmdDef is the shape IkasForge registers: the names a command answers
// to and the function that runs it, held as a value.
type cmdDef struct {
	names []string
	run   func([]string) int
}

var cmdTable []cmdDef

func init() {
	cmdTable = []cmdDef{
		{[]string{"alpha"}, cmdAlpha},
		{[]string{"beta"}, cmdBeta},
	}
}

// run is the dispatcher: it selects a table entry by name and calls the
// function the entry holds. The handlers never appear here as callees.
func run(args []string) int {
	for _, c := range cmdTable {
		for _, name := range c.names {
			if len(args) > 0 && args[0] == name {
				return c.run(args[1:])
			}
		}
	}
	return usage()
}

// directDispatch writes the same dispatch as direct calls. Its targets
// are plain callees and the graph links them.
func directDispatch(args []string) int {
	if len(args) > 0 && args[0] == "alpha" {
		return cmdAlpha(args[1:])
	}
	return usage()
}

func usage() int { return 2 }
