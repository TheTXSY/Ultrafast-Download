# Desktop engineering decisions

## 0.8.0 · Cap preview packets at the decoder

A one-second request at 12 fps can yield 13 frames when a keyframe starts at a fractional timestamp. The generated movie in [the Flow check](../tools/smoke_flow.py) reproduced this when seeking to 461 s from a window starting at 459.0616 s. The extra frame shifted the boundary between playback packets.

Keep the time limit and also cap output at the rounded-up frame budget for each packet. Verify the frame count after a non-aligned seek, then verify disjoint range coverage and the digest of the delivered file.

## 0.8.0 · Test byte ranges against the actual member

A fixture returned a matching 206 header but wrote the complete ZIP starting at offset zero. The directory lookup failed even though the headers looked valid. Slice the response bytes using the inclusive range and compare the selected file with the expected content after delivery. The [offscreen Flow check](../tools/smoke_headless.py) exercises the menu and search field as well.

## 0.7.3 · Release scroll anchors when retiring a material list

Removing the list and clearing the selection control map appeared sufficient to free the old page. After four visits in the offscreen workload, all four sampled rows remained reachable after collection. A reference trace led from the window's long-lived scroll presenter through its anchor candidates to a retired row.

Unregister realized containers before clearing the item source and detaching the view. Keep selections on the asset model. The test must also release its own reference to the search box before checking weak references. With both changes, zero of four sampled rows remained reachable.

Run the [desktop footprint check](technical-reference.md) after changes to virtualization, page navigation or scroll ownership. A small visual tree alone cannot show whether earlier pages are collectible.
