# Desktop engineering decisions

## 0.7.3 · Release scroll anchors when retiring a material list

Removing the list and clearing the selection control map appeared sufficient to free the old page. After four visits in the offscreen workload, all four sampled rows remained reachable after collection. A reference trace led from the window's long-lived scroll presenter through its anchor candidates to a retired row.

Unregister realized containers before clearing the item source and detaching the view. Keep selections on the asset model. The test must also release its own reference to the search box before checking weak references. With both changes, zero of four sampled rows remained reachable.

Run the [desktop footprint check](technical-reference.md) after changes to virtualization, page navigation or scroll ownership. A small visual tree alone cannot show whether earlier pages are collectible.
