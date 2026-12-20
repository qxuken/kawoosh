# Workflows

Put the caret on a link and press `gx` to read more. `<C-o>` brings you back.
In the default keymap, `<leader>` is Space and `<C-n>` means Ctrl+n.

## Try it without a project

| What you want to do | Where to start |
|---|---|
| Rename several occurrences together | `:tutor` starts with [multiple selections](editing.md#multiple-selections). |
| Check a second lead without losing a selection | `:tutor fork` lets you [open the first lead in a new tab](editing.md#keep-the-fork). |
| Read a dense JSON response | `:tutor json` lets you [expand and compact](editing.md#node-actions) a nested object. |

## Narrow a long list of matches

Press `<leader>ss`, search for a common word in your project and press Enter.
Move into the results with `<C-j>`. Select a second word on a matching line with `viw`.
Press `<leader>sk` to keep lines containing that example, or `<leader>sd` to drop them.
Remove the filter with `<A-x>`. [Search by example](search.md#search-by-example) keeps the original query.

## Find what changed since a test passed

With the files you are working on open and saved, run your usual test command with `:compile`.
After a pass, press `r` in that buffer to rerun it as you work.
If it fails, type `:since-pass` there. Changes near reported errors come first.
The [review](code.md#since-last-pass) covers open files. Editing an excerpt changes its source.

## See what a crash would cost

Run `:recovery` while you have unsaved edits. Look for `+` lines in the report.
Those edits are missing from the stored copy. The [comparison](memory.md#rehearse-crash-recovery)
is read-only. You can check it without quitting or forcing a draft write.
