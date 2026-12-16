//! The control tree, built in code: there is no XAML compiler for Rust, so
//! layout that would be markup in C# is plain calls here.
//!
//! ```text
//! Window (Mica)
//! └─ Grid: [top bar: Auto] [NavigationView: *] [status: Auto]
//!    ├─ StackPanel: ⏮ ⏯ ⏭  position slider  now playing  search
//!    ├─ NavigationView (one item per view; only Music has content)
//!    │  └─ ListView (the Music view's tracks)
//!    └─ TextBlock status line
//! ```

use emusic_ui::state::View;
use emusic_winui::Microsoft::UI::Xaml::Controls::{
    AutoSuggestBox, AutoSuggestBoxTextChangedEventArgs, AutoSuggestionBoxTextChangeReason, Button,
    Grid, ListView, ListViewSelectionMode, NavigationView, NavigationViewItem,
    NavigationViewPaneDisplayMode, Orientation, RowDefinition, Slider, StackPanel, Symbol,
    SymbolIcon, TextBlock,
};
use emusic_winui::Microsoft::UI::Xaml::Media::MicaBackdrop;
use emusic_winui::Microsoft::UI::Xaml::{
    FrameworkElement, GridLength, GridUnitType, RoutedEventHandler, TextTrimming, Thickness,
    UIElement, VerticalAlignment, Window, WindowEventArgs,
};
use windows::Foundation::{PropertyValue, TypedEventHandler};
use windows::Graphics::SizeInt32;
use windows_core::{HSTRING, IInspectable, Interface, Result};

use crate::events::{self, UiEvent};

/// The controls the model updates after a tick.
pub struct Ui {
    pub window: Window,
    pub list: ListView,
    pub now_playing: TextBlock,
    pub position: Slider,
    pub status: TextBlock,
}

/// Builds and shows the main window.
pub fn build(width: i32, height: i32) -> Result<Ui> {
    let window = Window::new()?;
    window.SetTitle(&HSTRING::from("emusic (WinUI spike)"))?;
    window.SetSystemBackdrop(&MicaBackdrop::new()?)?;

    let root = Grid::new()?;
    for unit in [GridUnitType::Auto, GridUnitType::Star, GridUnitType::Auto] {
        let row = RowDefinition::new()?;
        row.SetHeight(GridLength {
            Value: 1.0,
            GridUnitType: unit,
        })?;
        root.RowDefinitions()?.Append(&row)?;
    }

    let (top_bar, now_playing, position) = top_bar()?;
    let list = ListView::new()?;
    list.SetSelectionMode(ListViewSelectionMode::Single)?;
    list.SetIsItemClickEnabled(true)?;
    events::on_row_click(&list)?;
    let nav = navigation(&list)?;
    let status = TextBlock::new()?;
    status.SetMargin(margin(16.0, 4.0))?;

    place(&root, &top_bar, 0)?;
    place(&root, &nav, 1)?;
    place(&root, &status, 2)?;
    window.SetContent(&root)?;

    window.Closed(&TypedEventHandler::<IInspectable, WindowEventArgs>::new(
        |_, _| {
            events::post(UiEvent::Closed);
            Ok(())
        },
    ))?;
    window.AppWindow()?.Resize(SizeInt32 {
        Width: width,
        Height: height,
    })?;
    window.Activate()?;

    Ok(Ui {
        window,
        list,
        now_playing,
        position,
        status,
    })
}

/// Transport buttons, position, now-playing text and the search box.
fn top_bar() -> Result<(StackPanel, TextBlock, Slider)> {
    let bar = StackPanel::new()?;
    bar.SetOrientation(Orientation::Horizontal)?;
    bar.SetSpacing(8.0)?;
    bar.SetMargin(margin(12.0, 8.0))?;

    for (symbol, event) in [
        (Symbol::Previous, UiEvent::Previous),
        (Symbol::Play, UiEvent::PlayPause),
        (Symbol::Next, UiEvent::Next),
    ] {
        let button = Button::new()?;
        button.SetContent(&SymbolIcon::CreateInstanceWithSymbol(symbol)?)?;
        button.Click(&RoutedEventHandler::new(move |_, _| {
            events::post(event.clone());
            Ok(())
        }))?;
        bar.Children()?.Append(&button)?;
    }

    let position = Slider::new()?;
    position.SetWidth(240.0)?;
    position.SetIsEnabled(false)?;
    position.SetVerticalAlignment(VerticalAlignment::Center)?;
    bar.Children()?.Append(&position)?;

    let now_playing = TextBlock::new()?;
    now_playing.SetWidth(320.0)?;
    now_playing.SetTextTrimming(TextTrimming::CharacterEllipsis)?;
    now_playing.SetVerticalAlignment(VerticalAlignment::Center)?;
    bar.Children()?.Append(&now_playing)?;

    let search = AutoSuggestBox::new()?;
    search.SetWidth(280.0)?;
    search.SetPlaceholderText(&HSTRING::from("Search"))?;
    search.TextChanged(&TypedEventHandler::<
        AutoSuggestBox,
        AutoSuggestBoxTextChangedEventArgs,
    >::new(|sender, args| {
        if args.ok()?.Reason()? == AutoSuggestionBoxTextChangeReason::UserInput {
            let text = sender.ok()?.Text()?.to_string_lossy();
            events::post(UiEvent::Search(text));
        }
        Ok(())
    }))?;
    bar.Children()?.Append(&search)?;

    Ok((bar, now_playing, position))
}

/// The view switcher: one item per view, like the other frontends'
/// navigators. Only Music is wired; the spike measures, it does not port.
fn navigation(content: &ListView) -> Result<NavigationView> {
    let nav = NavigationView::new()?;
    nav.SetPaneDisplayMode(NavigationViewPaneDisplayMode::Left)?;
    nav.SetIsSettingsVisible(true)?;
    let items = nav.MenuItems()?;
    let mut music = None;
    for view in View::ALL {
        if view == View::Settings {
            continue;
        }
        let item = NavigationViewItem::new()?;
        item.SetContent(&PropertyValue::CreateString(&HSTRING::from(view.label()))?)?;
        item.SetIcon(&SymbolIcon::CreateInstanceWithSymbol(symbol_for(view))?)?;
        items.Append(&item.cast::<IInspectable>()?)?;
        if view == View::Music {
            music = Some(item);
        }
    }
    if let Some(music) = music {
        nav.SetSelectedItem(&music)?;
    }
    nav.SetContent(content)?;
    Ok(nav)
}

fn symbol_for(view: View) -> Symbol {
    match view {
        View::Music => Symbol::Audio,
        View::Albums => Symbol::Pictures,
        View::Artists => Symbol::People,
        View::Genres => Symbol::Tag,
        View::Folders => Symbol::Folder,
        View::Starred => Symbol::Favorite,
        View::MostPlayed => Symbol::Like,
        View::History => Symbol::Clock,
        View::NowPlaying => Symbol::Play,
        View::Visualization => Symbol::SlideShow,
        View::Playlist => Symbol::List,
        View::Settings => Symbol::Setting,
    }
}

fn place(grid: &Grid, child: &impl Interface, row: i32) -> Result<()> {
    let element: FrameworkElement = child.cast()?;
    Grid::SetRow(&element, row)?;
    grid.Children()?.Append(&element.cast::<UIElement>()?)?;
    Ok(())
}

fn margin(horizontal: f64, vertical: f64) -> Thickness {
    Thickness {
        Left: horizontal,
        Top: vertical,
        Right: horizontal,
        Bottom: vertical,
    }
}
