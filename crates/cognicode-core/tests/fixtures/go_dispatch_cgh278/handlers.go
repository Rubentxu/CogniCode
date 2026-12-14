package main

// The handlers the table registers as values. In the graph they have
// exactly one caller — the direct call in `directDispatch` — and none
// from the table or the dispatcher that invokes them through it.

func cmdAlpha(args []string) int { return 10 }

func cmdBeta(args []string) int { return 20 }
