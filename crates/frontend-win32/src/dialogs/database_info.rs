//! File -> Database info (#275): the library counts and database file details
//! from [`emusic_ui::panels::database_info`], with a "Rescan everything"
//! button. Shown as a modal window; it answers with what the user chose.

use emusic_ui::library_api::LibraryDataSource;
use emusic_ui::panels::database_info::fields;
use win32ui::prelude::*;
use win32ui::{WindowSpec, dip, row};

/// Width of the field-name column, in design units.
const LABEL_WIDTH: f32 = 120.0;
/// Height of one field row, in design units.
const ROW_HEIGHT: f32 = 24.0;
/// Vertical gap between field rows, in design units.
const ROW_SPACING: f32 = 4.0;
/// The dialog's client size is fitted to its content, in design units.
const MARGIN: f32 = 16.0;
/// Approximate width of one value character, in design units.
const CHAR_WIDTH: f32 = 8.0;
/// Gap between the last field row and the button row, in design units.
const BUTTON_GAP: f32 = 12.0;
/// Height of the Rescan/Close buttons, in design units.
const BUTTON_HEIGHT: f32 = 30.0;
/// Widths of the Rescan and Close buttons, in design units.
const RESCAN_WIDTH: f32 = 150.0;
const CLOSE_WIDTH: f32 = 90.0;
/// Extra client height below the buttons: the window's client area can come
/// out a few pixels short of the requested size, which used to squeeze the
/// button row.
const BOTTOM_SLACK: f32 = 12.0;
/// Narrowest client width, so the button row always fits.
const MIN_WIDTH: f32 = 380.0;

/// What the user chose in the dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DatabaseInfoChoice {
    /// Rescan every library folder.
    Rescan,
    /// Just close the dialog.
    Close,
}

enum Msg {
    Rescan,
    Close,
}

struct DatabaseInfoDialog {
    // Held so the controls outlive the layout that positions them.
    _labels: Vec<Label>,
    _rescan: Button<Msg>,
    _close: Button<Msg>,
}

impl DatabaseInfoDialog {
    fn new(ui: &mut Ui<Msg>, fields: &[(&'static str, String)], scanning: bool) -> Self {
        let mut labels = Vec::new();
        let mut layout = Layout::column()
            .spacing(dip(ROW_SPACING))
            .margins(Insets::all(dip(MARGIN)));
        for (name, value) in fields {
            let name = Label::new(ui, Rect::default(), name).expect("create field name label");
            let value = Label::new(ui, Rect::default(), value).expect("create field value label");
            layout = layout
                .item(row![name.width(dip(LABEL_WIDTH)), value.fill(1)].height(dip(ROW_HEIGHT)));
            labels.push(name);
            labels.push(value);
        }

        let rescan_text = if scanning {
            "Scanning..."
        } else {
            "Rescan everything"
        };
        let rescan = Button::new(ui, rescan_text)
            .expect("create rescan button")
            .on_click(|| Some(Msg::Rescan));
        rescan.set_enabled(!scanning);
        let close = Button::new(ui, "Close")
            .expect("create close button")
            .on_click(|| Some(Msg::Close));

        layout = layout.item(
            row![
                rescan.width(dip(RESCAN_WIDTH)),
                close.width(dip(CLOSE_WIDTH))
            ]
            .spacing(dip(8.0))
            .margins(Insets::new(dip(0.0), dip(BUTTON_GAP), dip(0.0), dip(0.0)))
            .height(dip(BUTTON_GAP + BUTTON_HEIGHT)),
        );
        ui.set_layout(layout);
        Self {
            _labels: labels,
            _rescan: rescan,
            _close: close,
        }
    }
}

impl App for DatabaseInfoDialog {
    type Msg = Msg;

    fn update(&mut self, msg: Msg, ui: &mut Ui<Msg>) {
        ui.close_with_result(match msg {
            Msg::Rescan => DatabaseInfoChoice::Rescan,
            Msg::Close => DatabaseInfoChoice::Close,
        });
    }
}

/// Shows the modal dialog over `ui`'s window and returns the user's choice
/// (`None` when it was dismissed with the window's close button).
pub fn show<M: 'static>(ui: &Ui<M>, library: &dyn LibraryDataSource) -> Option<DatabaseInfoChoice> {
    let fields = fields(library);
    let scanning = library.is_scanning();
    let longest = fields
        .iter()
        .map(|(_, value)| value.chars().count())
        .max()
        .unwrap_or(0);
    let width = (2.0 * MARGIN + LABEL_WIDTH + longest as f32 * CHAR_WIDTH).max(MIN_WIDTH);
    let height = client_height(fields.len());
    ui.open_modal(
        WindowSpec::new("Database info").size(dip(width), dip(height)),
        move |ui| DatabaseInfoDialog::new(ui, &fields, scanning),
    )
}

/// The client height that fits `rows` field rows, the gap and the button row
/// inside the margins (each row followed by the column's spacing), plus
/// [`BOTTOM_SLACK`].
fn client_height(rows: usize) -> f32 {
    let rows = rows as f32;
    2.0 * MARGIN
        + rows * ROW_HEIGHT
        + rows * ROW_SPACING
        + BUTTON_GAP
        + BUTTON_HEIGHT
        + BOTTOM_SLACK
}
