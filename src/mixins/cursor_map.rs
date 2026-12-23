fn cursor_map(game: &mut Game<'_>) {
    let raw = game.cursor.input();
    let mapped = mod_spatial_gui::on_cursor_moved(raw.0, raw.1);
    // Keep the pointer's physical position, and its f64 position when nothing was mapped.
    if mapped != raw {
        game.cursor.position = (f64::from(mapped.0), f64::from(mapped.1));
    }
}
