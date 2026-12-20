# Keep the fork

You want to slow down two network retries. Halfway through, you decide to check the spinner delay first.

1. Press `G` then `0` to reach the first number on the last line.
2. Press `<C-n>` twice to select both numbers. Leave them selected.
3. Press `<C-o>` to go back, then `8G` to jump here instead.
120 ms before the spinner appears

4. Type `:jumps` and press Enter. Press `j` to preview the alternate route.
5. Press `<C-t>` to open it in a new tab. Both numbers are selected again.
6. Press `c`, type `500`, then press Escape twice. Press Ctrl+Shift+Tab to return to the spinner.

The two tabs share your edits. Each keeps its own place and selections.
Try `:tutor fork` again with Enter instead of `<C-t>` to switch routes in one tab.

250 ms before retry, 250 ms before reconnect
