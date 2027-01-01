//! The window of the player: a page with everything there is, and one for what plays

use crate::covers::{Covers, LARGE, Read, SMALL};
use crate::gtk::app::{self as window, Cells, Spot, Use};
use crate::gtk::mpv::{News, Player, set_marks, show_pointer};
use crate::gtk::{self, Align, Fit, Object, Screen};
use crate::mpris::{self, Press};
use crate::{ID, app};
use ashlar_native::json::{Json, object};
use ashlar_native::wayland::Awake;
use ashlar_native::player::{self, By, Chapter, Kind, Library, Liked, Places, Queue, Repeat, Shuffle, Smart, Song, Station};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A song counts as played after this many seconds.
const COUNTS: f64 = 30.0;
/// The buttons on a film leave after this time.
const CONTROLS_MS: u32 = 3200;
const SKIP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Videos,
    Albums,
    Artists,
    Songs,
    Playlists,
    Radio,
    Genres,
    Composers,
    Folders,
}

const TABS: [(Tab, &str); 9] = [
    (Tab::Videos, "Videos"), (Tab::Albums, "Albums"), (Tab::Artists, "Artists"), (Tab::Songs, "Songs"), (Tab::Playlists, "Playlists"),
    (Tab::Radio, "Radio"), (Tab::Genres, "Genres"), (Tab::Composers, "Composers"), (Tab::Folders, "Folders"),
];

#[derive(Clone, Debug, PartialEq)]
enum Place {
    Tab(Tab),
    Group(By, String),
    Smart(Smart),
    Playlist(PathBuf),
    /// The songs that were put aside, to hear them now or to make a playlist of them
    Quick,
}

#[derive(Clone)]
enum Does {
    Open(Place),
    /// A place in `playable`
    Play(usize),
}

struct Row {
    title: String,
    about: String,
    right: String,
    /// Whose cover it gets
    of: Option<PathBuf>,
    icon: &'static str,
    does: Does,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    List,
    Covers,
    Films,
}

/// What a place shows
struct Shown {
    title: String,
    rows: Vec<Row>,
    look: Look,
    playable: Vec<PathBuf>,
}

/// The widgets of one cell
struct Cells1 {
    whole: Object,
    title: Object,
    about: Object,
    right: Object,
    icon: Object,
    picture: Object,
    more: Object,
    of: Option<PathBuf>,
}

/// What plays
struct Playing {
    path: PathBuf,
    kind: Kind,
    song: Song,
    station: Option<Station>,
    /// Which address of the station
    address: usize,
    chapters: Vec<Chapter>,
    heard: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Sleep {
    Off,
    At(Instant),
    AtTheEnd,
}

/// The buttons and the time. They are there twice: below the picture, and on top of a film that fills the screen.
struct Controls {
    all: Object,
    now: Object,
    length: Object,
    slider: Object,
    play: Object,
    shuffle: Object,
    repeat: Object,
    full: Object,
    /// Nobody can move on in a radio station.
    times: Object,
    /// The name of the film, and its chapter. Songs have theirs in the middle of the page.
    words: Object,
}

struct Window {
    me: Weak<Window>,
    player: RefCell<Option<Player>>,
    awake: RefCell<Option<Awake>>,
    window: RefCell<Option<Object>>,
    frame: RefCell<Option<Object>>,
    title: Object,
    back: Object,
    find: Object,
    toasts: Object,
    pages: Object,

    // Everything there is
    shelf: Object,
    shelf_layers: Object,
    tabs: RefCell<Vec<(Tab, Object)>>,
    search: Object,
    head: Object,
    head_text: Object,
    head_play: Object,
    head_shuffle: Object,
    head_save: Object,
    cells: Cells,
    looks: RefCell<HashMap<usize, Cells1>>,
    scroller: Object,
    empty: Object,
    empty_text: Object,
    empty_folder: Object,
    wait: Object,
    menu: RefCell<Option<Object>>,
    small: Object,
    small_cover: Object,
    small_title: Object,
    small_about: Object,
    small_play: Object,
    small_time: Object,

    // What plays
    stage: Object,
    stage_layers: Object,
    film: RefCell<Option<Object>>,
    song_page: Object,
    cover: Object,
    song_title: Object,
    song_about: Object,
    song_quality: Object,
    controls: RefCell<Vec<Controls>>,
    more: RefCell<Option<Object>>,
    now_page: RefCell<Option<Object>>,
    /// Which of the two pages is shown
    now: Cell<bool>,

    library: RefCell<Library>,
    tags: RefCell<HashMap<PathBuf, Song>>,
    liked: RefCell<HashMap<PathBuf, Liked>>,
    places: RefCell<Places>,
    quick: RefCell<Vec<PathBuf>>,
    covers: Covers,
    looked: Cell<Instant>,
    looking: Cell<bool>,
    place: RefCell<Place>,
    shown: RefCell<Shown>,
    /// How many cells there are
    count: Cell<usize>,
    look: Cell<Option<Look>>,

    queue: RefCell<Queue>,
    playing: RefCell<Option<Playing>>,
    /// mpv knows this one already, and goes on with it without a gap.
    next: RefCell<Option<PathBuf>>,
    over: Cell<bool>,
    failures: Cell<usize>,
    number: Cell<u64>,
    paused: Cell<bool>,
    length: Cell<f64>,
    shuffle: Cell<Shuffle>,
    repeat: Cell<Repeat>,
    sleep: Cell<Sleep>,
    /// The program itself moves the slider.
    quiet: Cell<bool>,
    ready: Cell<bool>,
    waits_for_screen: Cell<bool>,
    saved: Cell<Instant>,
    taps: Cell<u32>,
    touched: Cell<u32>,
    full: Cell<bool>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn is_web(path: &Path) -> bool {
    path.to_str().is_some_and(|path| path.starts_with("http://") || path.starts_with("https://"))
}

fn kind_of(path: &Path) -> Kind {
    if is_web(path) { Kind::Station } else { player::kind_of(path).unwrap_or(Kind::Video) }
}

fn count_text(count: usize) -> String {
    if count == 1 { "1 song".into() } else { format!("{count} songs") }
}

fn length_text(song: &Song) -> String {
    if song.seconds > 0 { player::time_text(f64::from(song.seconds)) } else { String::new() }
}

fn chapter_name(chapters: &[Chapter], at: usize) -> String {
    if chapters[at].name.is_empty() { format!("Chapter {}", at + 1) } else { chapters[at].name.clone() }
}

fn random() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |time| time.as_nanos() as u64)
}

fn quick_file() -> PathBuf {
    player::data().join("quick-list.m3u8")
}

fn flat(icon: &str, about: &str) -> Object {
    gtk::icon_button(icon).class("flat").tooltip(about).never_focused()
}

impl Window {
    fn new() -> Rc<Window> {
        let shelf = gtk::column(0).vexpand();
        let shelf_layers = gtk::overlay(&shelf);
        let pages = gtk::stack(180).vexpand();
        window::fade(&pages);
        let data = player::data();
        let choices = Json::parse(&std::fs::read_to_string(data.join("choices.json")).unwrap_or_default()).unwrap_or(Json::Null);
        let tab = TABS.iter().find(|(_, name)| *name == choices.text("tab")).map_or(Tab::Albums, |(tab, _)| *tab);
        let cells = Cells::new();
        cells.open_at_once();
        let (stage, stage_layers) = {
            let stage = gtk::stack(0).hexpand().vexpand();
            (stage.clone(), gtk::overlay(&stage).class("player-stage").clipped())
        };
        Rc::new_cyclic(|me: &Weak<Window>| {
            let read = me.clone();
            Window {
                me: me.clone(),
                player: RefCell::default(),
                awake: RefCell::default(),
                window: RefCell::default(),
                frame: RefCell::default(),
                title: gtk::label("Player").class("title").cut_off(),
                back: gtk::icon_button("go-previous-symbolic").tooltip("Back").never_focused(),
                find: gtk::icon_button("system-search-symbolic").tooltip("Search (Ctrl+F)").never_focused(),
                toasts: window::toasts(&pages),
                pages,
                tabs: RefCell::default(),
                search: gtk::search_field("Songs, albums, artists, videos").margins(2, 12, 6),
                head: gtk::row(8).class("player-head"),
                head_text: gtk::label("").class("title-2").left().cut_off().hexpand(),
                head_play: gtk::button("Play").class("suggested-action"),
                head_shuffle: gtk::button("Shuffle"),
                head_save: gtk::icon_button("view-more-symbolic").tooltip("More"),
                scroller: gtk::scroller(&cells.view.clone().class("player-cells"), false).vexpand(),
                cells,
                looks: RefCell::default(),
                empty: gtk::column(14).centered(),
                empty_text: gtk::label("").class("player-empty").wrapped().lines_centered(),
                empty_folder: gtk::button("Open the Folder").class("suggested-action").halign(Align::Center),
                wait: gtk::wait_bar().class("running").valign(Align::Start),
                menu: RefCell::default(),
                small: gtk::row(10).class("player-small"),
                small_cover: gtk::picture_empty(Fit::Cover),
                small_title: gtk::label("").left().cut_off(),
                small_about: gtk::label("").class("dim-label").left().cut_off(),
                small_play: flat("media-playback-start-symbolic", "Play or pause (space bar)"),
                small_time: gtk::progress_bar(),
                shelf,
                shelf_layers,
                stage,
                stage_layers,
                film: RefCell::default(),
                song_page: gtk::column(4),
                cover: gtk::picture_empty(Fit::Contain),
                song_title: gtk::label("").class("title-1").wrapped().lines_centered().lines_at_most(2),
                song_about: gtk::label("").class("player-about").wrapped().lines_centered().lines_at_most(2),
                song_quality: gtk::label("").class("dim-label").lines_centered().cut_off().halign(Align::Center),
                controls: RefCell::default(),
                more: RefCell::default(),
                now_page: RefCell::default(),
                now: Cell::new(false),
                library: RefCell::default(),
                tags: RefCell::new(player::read_tags(&data.join("tags.tsv"))),
                liked: RefCell::new(player::read_liked(&data.join("liked.tsv"))),
                places: RefCell::new(Places::read(data.join("places.tsv"))),
                quick: RefCell::default(),
                covers: Covers::new(move |one| {
                    if let Some(window) = read.upgrade() {
                        window.cover_arrived(one);
                    }
                }),
                looked: Cell::new(Instant::now()),
                looking: Cell::new(false),
                place: RefCell::new(Place::Tab(tab)),
                shown: RefCell::new(Shown { title: String::new(), rows: Vec::new(), look: Look::List, playable: Vec::new() }),
                count: Cell::new(0),
                look: Cell::new(None),
                queue: RefCell::default(),
                playing: RefCell::default(),
                next: RefCell::default(),
                over: Cell::new(false),
                failures: Cell::new(0),
                number: Cell::new(0),
                paused: Cell::new(false),
                length: Cell::new(0.0),
                shuffle: Cell::new(match choices.text("shuffle") {
                    "songs" => Shuffle::Songs,
                    "albums" => Shuffle::Albums,
                    _ => Shuffle::Off,
                }),
                repeat: Cell::new(match choices.text("repeat") {
                    "all" => Repeat::All,
                    "one" => Repeat::One,
                    _ => Repeat::Off,
                }),
                sleep: Cell::new(Sleep::Off),
                quiet: Cell::new(false),
                ready: Cell::new(false),
                waits_for_screen: Cell::new(false),
                saved: Cell::new(Instant::now()),
                taps: Cell::new(0),
                touched: Cell::new(0),
                full: Cell::new(false),
            }
        })
    }

    /// Without mpv nothing can be played. It can be removed in the App Store.
    fn begin_player(&self) -> bool {
        // Hardware that reads films, sound of the same loudness, no gap between the songs of an album, and a radio that comes
        // back by itself
        const OPTIONS: [(&str, &str); 16] = [
            ("config", "no"), ("terminal", "no"), ("vo", "libmpv"), ("hwdec", "auto-safe"), ("idle", "yes"), ("keep-open", "no"),
            ("osc", "no"), ("osd-level", "0"), ("ytdl", "no"), ("audio-display", "no"), ("gapless-audio", "weak"), ("replaygain", "album"),
            ("sub-auto", "fuzzy"), ("audio-client-name", "Player"), ("network-timeout", "15"),
            ("stream-lavf-o", "reconnect=1,reconnect_streamed=1,reconnect_delay_max=8"),
        ];
        let me = self.me.clone();
        // For tests: "null" makes no sound.
        let sound = std::env::var("ASHLAR_PLAYER_SOUND").unwrap_or_default();
        let options: Vec<(&str, &str)> = OPTIONS.into_iter().chain((!sound.is_empty()).then_some(("ao", sound.as_str()))).collect();
        let player = Player::new(&options, move |news| {
            if let Some(window) = me.upgrade() {
                window.heard(news);
            }
        });
        let Some(player) = player else { return false };
        for name in ["pause", "duration", "media-title", "audio-params/samplerate", "paused-for-cache"] {
            player.follow(name);
        }
        let me = self.me.clone();
        let film = player.screen(move |works| {
            let Some(window) = me.upgrade() else { return };
            window.ready.set(works);
            if !works {
                window.toasts.add_toast("Videos have only their sound: the graphics driver does not work with the player.");
            }
            if window.waits_for_screen.replace(false) {
                window.load();
            }
        });
        let _ = film.clone().hexpand().vexpand();
        self.stage.add_page(&film);
        self.film.replace(Some(film));
        self.player.replace(Some(player));
        true
    }

    fn with_player<T>(&self, call: impl FnOnce(&Player) -> T) -> Option<T> {
        let player = self.player.borrow().clone();
        player.as_ref().map(call)
    }

    // ---- The page with everything there is

    fn build(&self) -> Object {
        let tabs = TABS.iter().fold(gtk::row(6).class("player-tabs"), |row, (tab, name)| {
            let button = gtk::button(name).never_focused();
            let tab = *tab;
            self.on_click(&button, move |window| {
                window.search.clear_typed();
                window.go(Place::Tab(tab));
            });
            self.tabs.borrow_mut().push((tab, button.clone()));
            row.with(&button)
        });
        self.search.on("search-changed", self.handler(|window, _| window.show_place(true)));
        self.search.show(false);
        self.on_click(&self.head_play, |window| window.play_shown(false));
        self.on_click(&self.head_shuffle, |window| window.play_shown(true));
        self.on_click(&self.head_save, |window| window.place_menu());
        let head = self.head.clone().with(&self.head_text).with(&self.head_shuffle).with(&self.head_play).with(&self.head_save);

        self.cells.view.on("activate", self.handler(|window, values| window.chose(values[1].uint() as usize)));
        self.on_click(&self.empty_folder, |window| {
            let video = *window.place.borrow() == Place::Tab(Tab::Videos);
            gtk::in_background(move || player::open_own_folder(video), |_| {});
        });
        let _ = self.empty.clone().with(&self.empty_text).with(&self.empty_folder);
        let layers = gtk::overlay(&self.scroller);
        layers.add_overlay(&self.empty);
        layers.add_overlay(&self.wait);
        self.empty.show(false);

        let _ = self.shelf.clone().with(&gtk::scroller(&tabs, true)).with(&self.search).with(&head).with(&layers).with(&self.build_small());
        let menu = window::menu_popover(&self.shelf_layers).class("player-popover");
        self.menu.replace(Some(menu));
        self.pages.add_page(&self.shelf_layers);
        let now = self.build_now();
        self.pages.add_page(&now);
        self.now_page.replace(Some(now));
        self.toasts.clone()
    }

    /// What plays, below the lists
    fn build_small(&self) -> Object {
        let cover = gtk::overlay(&window::image(46)).class("player-cover").clipped().valign(Align::Center);
        cover.add_overlay(&self.small_cover);
        let words = gtk::column(1).hexpand().valign(Align::Center).with(&self.small_title).with(&self.small_about);
        let open = gtk::button_with(&gtk::row(10).with(&cover).with(&words)).class("flat").hexpand().never_focused().tooltip("Show what plays");
        self.on_click(&open, |window| window.show_now(true));
        let back = flat("media-skip-backward-symbolic", "The one before");
        self.on_click(&back, |window| window.skip_back());
        self.on_click(&self.small_play, |window| window.toggle());
        let next = flat("media-skip-forward-symbolic", "The next one");
        self.on_click(&next, |window| window.skip(false));
        let buttons = gtk::row(2).valign(Align::Center).with(&back).with(&self.small_play).with(&next);
        let _ = self.small.clone().with(&open).with(&buttons);
        let all = gtk::column(0).class("player-small-all").with(&self.small_time).with(&self.small);
        self.small.show(false);
        self.small_time.show(false);
        all
    }

    fn go(&self, place: Place) {
        self.place.replace(place);
        self.show_place(false);
        self.save_choices();
    }

    fn save_choices(&self) {
        let place = self.place.borrow().clone();
        let tab = TABS.iter().find(|(tab, _)| Self::tab_of(&place) == *tab).map_or("", |(_, name)| *name);
        let shuffle = match self.shuffle.get() {
            Shuffle::Off => "off",
            Shuffle::Songs => "songs",
            Shuffle::Albums => "albums",
        };
        let repeat = match self.repeat.get() {
            Repeat::Off => "off",
            Repeat::All => "all",
            Repeat::One => "one",
        };
        let text = object([("tab", tab.into()), ("shuffle", shuffle.into()), ("repeat", repeat.into())]).pretty();
        let _ = std::fs::create_dir_all(player::data()).and_then(|()| std::fs::write(player::data().join("choices.json"), text));
    }

    fn tab_of(place: &Place) -> Tab {
        match place {
            Place::Tab(tab) => *tab,
            Place::Group(By::Album, _) => Tab::Albums,
            Place::Group(By::Artist, _) => Tab::Artists,
            Place::Group(By::Genre, _) => Tab::Genres,
            Place::Group(By::Composer, _) => Tab::Composers,
            Place::Group(By::Folder, _) => Tab::Folders,
            Place::Smart(_) | Place::Playlist(_) | Place::Quick => Tab::Playlists,
        }
    }

    fn song_row(&self, library: &Library, at: usize, to: usize, numbered: bool) -> Row {
        let song = &library.songs[at];
        let title = if numbered && song.track > 0 { format!("{}. {}", song.track, song.title) } else { song.title.clone() };
        let stars = self.liked.borrow().get(&song.path).map_or(0, |liked| liked.stars);
        let right = [["", "★", "★★", "★★★", "★★★★", "★★★★★"][usize::from(stars.min(5))].to_string(), length_text(song)];
        let right = right.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("  ");
        let about = if numbered { song.artist.clone() } else { song.about() };
        Row { title, about, right, of: Some(song.path.clone()), icon: "audio-x-generic-symbolic", does: Does::Play(to) }
    }

    fn video_row(&self, video: &Song, to: usize) -> Row {
        let stopped = self.places.borrow().of(&video.path).map(|at| format!("Stopped at {}", player::time_text(at)));
        let about = [Some(length_text(video)).filter(|text| !text.is_empty()), stopped].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        Row { title: video.title.clone(), about, right: String::new(), of: Some(video.path.clone()), icon: "video-x-generic-symbolic", does: Does::Play(to) }
    }

    fn station_row(station: &Station, to: usize) -> Row {
        Row { title: station.name.clone(), about: station.genre.clone(), right: String::new(), of: Some(station.path.clone()), icon: "network-wireless-symbolic", does: Does::Play(to) }
    }

    fn songs_of(&self, title: &str, songs: &[usize], numbered: bool) -> Shown {
        let library = self.library.borrow();
        let rows = songs.iter().enumerate().map(|(to, at)| self.song_row(&library, *at, to, numbered)).collect();
        Shown { title: title.into(), rows, look: Look::List, playable: songs.iter().map(|at| library.songs[*at].path.clone()).collect() }
    }

    /// Files of a playlist, some of which may not be in the library
    fn files_of(&self, title: &str, files: Vec<PathBuf>) -> Shown {
        let library = self.library.borrow();
        let known: HashMap<&Path, usize> = library.songs.iter().enumerate().map(|(at, song)| (song.path.as_path(), at)).collect();
        let rows = files.iter().enumerate().map(|(to, file)| match known.get(file.as_path()) {
            Some(at) => self.song_row(&library, *at, to, false),
            None => Row { title: player::stem(file), about: String::new(), right: String::new(), of: Some(file.clone()), icon: "audio-x-generic-symbolic", does: Does::Play(to) },
        });
        Shown { title: title.into(), rows: rows.collect(), look: Look::List, playable: files }
    }

    fn groups_of(&self, by: By) -> Shown {
        let library = self.library.borrow();
        let groups = library.groups(by);
        let (look, icon) = match by {
            By::Album => (Look::Covers, "media-optical-symbolic"),
            By::Artist => (Look::List, "avatar-default-symbolic"),
            By::Folder => (Look::List, "folder-symbolic"),
            _ => (Look::List, "audio-x-generic-symbolic"),
        };
        let playable = groups.iter().flat_map(|group| &group.songs).map(|at| library.songs[*at].path.clone()).collect();
        let rows = groups.into_iter().map(|group| Row {
            about: if by == By::Album { group.about } else { count_text(group.songs.len()) },
            title: group.name,
            right: String::new(),
            of: group.songs.first().map(|at| library.songs[*at].path.clone()),
            icon,
            does: Does::Open(Place::Group(by, group.key)),
        });
        Shown { title: String::new(), rows: rows.collect(), look, playable }
    }

    fn playlists(&self) -> Shown {
        let library = self.library.borrow();
        let row = |title: &str, count: usize, icon, place| Row { title: title.into(), about: count_text(count), right: String::new(), of: None, icon, does: Does::Open(place) };
        let liked = self.liked.borrow();
        let mut rows = vec![row("Quick List", self.quick.borrow().len(), "view-list-symbolic", Place::Quick)];
        for (list, name, icon) in [
            (Smart::MostPlayed, "Most Played", "emblem-favorite-symbolic"), (Smart::TopRated, "Top Rated", "starred-symbolic"), (Smart::New, "Recently Added", "document-open-recent-symbolic"),
        ] {
            rows.push(row(name, library.smart(list, &liked).len(), icon, Place::Smart(list)));
        }
        for file in &library.playlists {
            rows.push(row(&player::stem(file), library.in_playlist(file).len(), "view-list-symbolic", Place::Playlist(file.clone())));
        }
        Shown { title: String::new(), rows, look: Look::List, playable: Vec::new() }
    }

    fn found(&self, words: &str) -> Shown {
        /// More than anybody reads
        const MOST: usize = 400;
        let library = self.library.borrow();
        let (mut rows, mut playable) = (Vec::new(), Vec::new());
        for video in library.videos.iter().filter(|video| video.has(words)) {
            rows.push(self.video_row(video, playable.len()));
            playable.push(video.path.clone());
        }
        let small = words.to_lowercase();
        for station in library.stations.iter().filter(|station| small.split_whitespace().all(|word| station.name.to_lowercase().contains(word))) {
            rows.push(Self::station_row(station, playable.len()));
            playable.push(station.path.clone());
        }
        for (at, song) in library.songs.iter().enumerate().filter(|(_, song)| song.has(words)).take(MOST) {
            rows.push(self.song_row(&library, at, playable.len(), false));
            playable.push(song.path.clone());
        }
        Shown { title: String::new(), rows, look: Look::List, playable }
    }

    fn content(&self, place: &Place) -> Shown {
        match place {
            Place::Tab(Tab::Videos) => {
                let library = self.library.borrow();
                let rows = library.videos.iter().enumerate().map(|(to, video)| self.video_row(video, to)).collect();
                Shown { title: String::new(), rows, look: Look::Films, playable: library.videos.iter().map(|video| video.path.clone()).collect() }
            }
            Place::Tab(Tab::Radio) => {
                let library = self.library.borrow();
                let rows = library.stations.iter().enumerate().map(|(to, station)| Self::station_row(station, to)).collect();
                Shown { title: String::new(), rows, look: Look::List, playable: library.stations.iter().map(|station| station.path.clone()).collect() }
            }
            Place::Tab(Tab::Songs) => {
                let songs = self.library.borrow().by_title();
                self.songs_of("", &songs, false)
            }
            Place::Tab(Tab::Albums) => self.groups_of(By::Album),
            Place::Tab(Tab::Artists) => self.groups_of(By::Artist),
            Place::Tab(Tab::Genres) => self.groups_of(By::Genre),
            Place::Tab(Tab::Composers) => self.groups_of(By::Composer),
            Place::Tab(Tab::Folders) => self.groups_of(By::Folder),
            Place::Tab(Tab::Playlists) => self.playlists(),
            Place::Group(by, key) => {
                let group = self.library.borrow().groups(*by).into_iter().find(|group| group.key == *key);
                group.map_or_else(|| self.songs_of("", &[], false), |group| self.songs_of(&group.name, &group.songs, *by == By::Album))
            }
            Place::Smart(list) => {
                let songs = self.library.borrow().smart(*list, &self.liked.borrow());
                let name = match list {
                    Smart::MostPlayed => "Most Played",
                    Smart::TopRated => "Top Rated",
                    Smart::New => "Recently Added",
                };
                self.songs_of(name, &songs, false)
            }
            Place::Playlist(file) => {
                let files = self.library.borrow().in_playlist(file);
                self.files_of(&player::stem(file), files)
            }
            Place::Quick => self.files_of("Quick List", self.quick.borrow().clone()),
        }
    }

    /// `stay`: it is the same place as before, with something else in it.
    fn show_place(&self, stay: bool) {
        let place = self.place.borrow().clone();
        let words = self.search.typed();
        let searching = !words.trim().is_empty();
        let shown = if searching { self.found(&words) } else { self.content(&place) };
        let tab = Self::tab_of(&place);
        for (own, button) in self.tabs.borrow().iter() {
            button.set_class("suggested-action", *own == tab && !searching);
        }
        let is_tab = matches!(place, Place::Tab(_));
        self.back.show(!is_tab || searching || self.is_now());
        self.head.show(!shown.title.is_empty() || (!searching && matches!(tab, Tab::Songs | Tab::Albums) && !shown.playable.is_empty()));
        self.head_text.set_text(if !shown.title.is_empty() {
            &shown.title
        } else if tab == Tab::Albums {
            "All Albums"
        } else {
            "All Songs"
        });
        [&self.head_play, &self.head_shuffle].iter().for_each(|button| button.enable(!shown.playable.is_empty()));
        self.head_save.show(!is_tab && !shown.playable.is_empty());
        self.empty.show(shown.rows.is_empty() && !self.looking.get());
        self.empty_folder.show(!searching && is_tab);
        self.empty_text.set_text(match (searching, &place) {
            (true, _) => "Nothing was found.",
            (_, Place::Tab(Tab::Videos)) => "Put videos into your Videos folder, and they are here. So are those in a folder “Videos” on a memory card or USB drive.",
            (_, Place::Tab(_)) => "Put songs into your Music folder, and they are here. So are those in a folder “Music” on a memory card or USB drive.",
            (_, Place::Quick) => "Hold a song, or tap ⋯ next to it, to put it into this list.",
            _ => "There is nothing here yet.",
        });
        let titles: Vec<String> = shown.rows.iter().map(|row| row.title.clone()).collect();
        let look = shown.look;
        let scrolled = self.scroller.scrolled().0;
        // First without cells, as they would look into the new list for the old places.
        self.cells.change(0, self.count.replace(titles.len()), &[]);
        self.shown.replace(shown);
        if self.look.replace(Some(look)) != Some(look) {
            self.make_cells(look);
        }
        self.cells.change(0, 0, &titles);
        if stay {
            let scroller = self.scroller.clone();
            gtk::once_after(30, move || scroller.scroll_to(scrolled));
        } else {
            self.scroller.scroll_to_top();
        }
        self.name_window();
    }

    fn make_cells(&self, look: Look) {
        self.looks.borrow_mut().clear();
        let me = self.me.clone();
        self.cells.view.set_class("covers", look != Look::List);
        self.cells.make(if look == Look::List { 1 } else { 12 }, move |now, cell| {
            let Some(window) = me.upgrade() else { return };
            match now {
                Use::New => window.new_cell(cell, look),
                Use::Shown => window.fill_cell(cell),
                Use::Hidden => {
                    if let Some(parts) = window.looks.borrow_mut().get_mut(&cell.id())
                        && let Some(path) = parts.of.take()
                    {
                        window.covers.forget(&path);
                    }
                }
                Use::Gone => drop(window.looks.borrow_mut().remove(&cell.id())),
            }
        });
    }

    fn new_cell(&self, cell: &Spot, look: Look) {
        let (width, height) = match look {
            Look::List => (44, 44),
            Look::Covers => (150, 150),
            Look::Films => (208, 117),
        };
        let icon = window::image(if look == Look::List { 22 } else { 48 }).size(width, height);
        let picture = gtk::picture_empty(Fit::Cover);
        let cover = gtk::overlay(&icon).class("player-cover").clipped().centered();
        cover.add_overlay(&picture);
        let (title, about, right) = (gtk::label(""), gtk::label("").class("dim-label"), gtk::label("").class("dim-label"));
        let more = flat("view-more-symbolic", "More").valign(Align::Center);
        let whole = if look == Look::List {
            let words = gtk::column(1).hexpand().valign(Align::Center).with(&title.clone().left().cut_off()).with(&about.clone().left().cut_off());
            gtk::row(12).class("player-line").with(&cover).with(&words).with(&right).with(&more)
        } else {
            let letters = width / 9;
            let title = title.clone().anywhere().lines_centered().lines_at_most(2).at_most(letters);
            gtk::column(4).class("player-cell").with(&cover).with(&title).with(&about.clone().lines_centered().cut_off().at_most(letters).halign(Align::Center))
        };
        let (at, at_hold, place) = (cell.finder(), Rc::new(cell.finder()), whole.faint());
        let place = Rc::new(place);
        let from = place.clone();
        self.on_click(&more, move |window| {
            if let (Some(at), Some(whole)) = (at(), from.get()) {
                window.row_menu(at, &whole, (f64::from(whole.width()) - 24.0, f64::from(whole.height()) / 2.0));
            }
        });
        let long = gtk::long_press_gesture();
        long.only_fingers();
        for (gesture, first) in [(long, 1), (gtk::right_click_gesture(), 2)] {
            let (at, place) = (at_hold.clone(), place.clone());
            gesture.on("pressed", self.handler(move |window, values| {
                if let (Some(at), Some(whole)) = (at(), place.get()) {
                    values[0].object().claim();
                    window.row_menu(at, &whole, (values[first].double(), values[first + 1].double()));
                }
            }));
            whole.add_controller(gesture);
        }
        cell.set_child(&whole);
        self.looks.borrow_mut().insert(cell.id(), Cells1 { whole, title, about, right, icon, picture, more, of: None });
    }

    fn fill_cell(&self, cell: &Spot) {
        let Some(at) = cell.position() else { return };
        let shown = self.shown.borrow();
        let Some(row) = shown.rows.get(at) else { return };
        let mut looks = self.looks.borrow_mut();
        let Some(parts) = looks.get_mut(&cell.id()) else { return };
        parts.title.set_text(&row.title);
        parts.about.set_text(&row.about);
        parts.about.show(!row.about.is_empty());
        parts.right.set_text(&row.right);
        parts.icon.set_icon(row.icon);
        parts.more.show(matches!(row.does, Does::Play(_)));
        let plays = self.playing.borrow().as_ref().is_some_and(|playing| row.of.as_ref() == Some(&playing.path)) && matches!(row.does, Does::Play(_));
        parts.whole.set_class("plays", plays);
        parts.of = row.of.clone();
        match row.of.as_ref().and_then(|of| self.covers.of(of, SMALL)).flatten() {
            Some(texture) => parts.picture.set_picture(&texture),
            None => parts.picture.no_picture(),
        }
    }

    fn cover_arrived(&self, read: Read) {
        let (path, size) = read.0.clone();
        let Some(texture) = self.covers.keep(read) else { return };
        for parts in self.looks.borrow().values().filter(|parts| size == SMALL && parts.of.as_ref() == Some(&path)) {
            parts.picture.set_picture(&texture);
        }
        if self.playing.borrow().as_ref().is_some_and(|playing| playing.path == path) {
            if size == SMALL { self.small_cover.set_picture(&texture) } else { self.cover.set_picture(&texture) }
        }
    }

    /// Marks the one that plays.
    fn mark_rows(&self) {
        let playing = self.playing.borrow();
        for parts in self.looks.borrow().values() {
            let plays = parts.more.is_visible() && parts.of.is_some() && parts.of.as_ref() == playing.as_ref().map(|playing| &playing.path);
            parts.whole.set_class("plays", plays);
        }
    }

    fn chose(&self, at: usize) {
        let does = self.shown.borrow().rows.get(at).map(|row| row.does.clone());
        match does {
            Some(Does::Open(place)) => {
                self.search.clear_typed();
                self.go(place);
            }
            Some(Does::Play(to)) => {
                let all = self.shown.borrow().playable.clone();
                // The songs that were found, but not a film after them
                let kind = all.get(to).map(|path| kind_of(path));
                let first = all.iter().take(to).filter(|path| Some(kind_of(path)) == kind).count();
                self.play(all.into_iter().filter(|path| Some(kind_of(path)) == kind).collect(), first, self.shuffle.get());
            }
            None => {}
        }
    }

    /// Plays all of what is shown.
    fn play_shown(&self, mixed: bool) {
        let all = self.shown.borrow().playable.clone();
        if all.is_empty() {
            return;
        }
        let albums = *self.place.borrow() == Place::Tab(Tab::Albums);
        let first = if mixed { random() as usize % all.len() } else { 0 };
        let first = if albums { all.iter().position(|song| song.parent() == all[first].parent()).unwrap_or(0) } else { first };
        self.shuffle.set(match (mixed, albums) {
            (false, _) => Shuffle::Off,
            (_, true) => Shuffle::Albums,
            _ => Shuffle::Songs,
        });
        self.save_choices();
        self.play(all, first, self.shuffle.get());
    }

    // ---- Menus

    fn popup(&self, content: &Object, from: &Object, at: (f64, f64)) {
        let at = self.shelf_layers.from_window(from, at);
        if let Some(menu) = &*self.menu.borrow() {
            menu.popup_at(content, at.0 as i32, at.1 as i32);
        }
    }

    fn menu_line(&self, menu: &Object, text: &str, call: impl Fn(&Window) + 'static) {
        let button = gtk::button(text).class("flat");
        button.align_button_text();
        self.on_click(&button, move |window| {
            [&window.menu, &window.more].iter().filter_map(|menu| menu.borrow().clone()).for_each(|menu| menu.popdown());
            call(window);
        });
        let _ = menu.clone().with(&button);
    }

    fn row_menu(&self, at: usize, whole: &Object, place: (f64, f64)) {
        let path = self.shown.borrow().rows.get(at).filter(|row| matches!(row.does, Does::Play(_))).and_then(|row| row.of.clone());
        let Some(path) = path else { return };
        let menu = gtk::column(2).class("player-menu");
        if kind_of(&path) == Kind::Song {
            let song = path.clone();
            self.menu_line(&menu, "Play Next", move |window| {
                if window.playing.borrow().is_none() {
                    return window.play(vec![song.clone()], 0, Shuffle::Off);
                }
                window.queue.borrow_mut().play_next(vec![song.clone()]);
                window.prepare();
                window.toasts.add_toast("It comes next.");
            });
            let in_quick = *self.place.borrow() == Place::Quick && self.search.typed().trim().is_empty();
            let song = path.clone();
            self.menu_line(&menu, if in_quick { "Take Out of the Quick List" } else { "Add to the Quick List" }, move |window| {
                {
                    let mut quick = window.quick.borrow_mut();
                    if in_quick { drop((at < quick.len()).then(|| quick.remove(at))) } else { quick.push(song.clone()) }
                    player::write_playlist(&quick_file(), &quick);
                }
                if in_quick { window.show_place(true) } else { window.toasts.add_toast("It is in the quick list.") }
            });
            let _ = menu.clone().with(&self.stars(&path));
        }
        if kind_of(&path) == Kind::Video && self.places.borrow().of(&path).is_some() {
            let video = path.clone();
            self.menu_line(&menu, "Play From the Start", move |window| {
                window.places.borrow_mut().keep(&video, 0.0, 0.0);
                window.play(vec![video.clone()], 0, Shuffle::Off);
            });
        }
        self.menu_line(&menu, "Show in Folder", move |window| window.show_folder(&path));
        self.popup(&menu, whole, place);
    }

    fn stars(&self, path: &Path) -> Object {
        let row = gtk::row(0).class("player-stars").halign(Align::Center);
        let now = self.liked.borrow().get(path).map_or(0, |liked| liked.stars);
        let buttons: Rc<RefCell<Vec<Object>>> = Rc::default();
        for star in 1..=5u8 {
            let button = gtk::button(if star <= now { "★" } else { "☆" }).class("flat").tooltip(&format!("{star} of 5. Once more takes it back."));
            let (path, all) = (path.to_path_buf(), Rc::downgrade(&buttons));
            self.on_click(&button, move |window| {
                let stars = {
                    let mut liked = window.liked.borrow_mut();
                    let one = liked.entry(path.clone()).or_default();
                    one.stars = if one.stars == star { 0 } else { star };
                    one.stars
                };
                if let Some(all) = all.upgrade() {
                    (1..).zip(all.borrow().iter()).for_each(|(at, button)| button.set_button_text(if at <= stars { "★" } else { "☆" }));
                }
                window.save_liked();
                window.show_place(true);
            });
            buttons.borrow_mut().push(button.clone());
            let _ = row.clone().with(&button);
        }
        // The buttons stay as long as the row does.
        row.on("destroy", move |_| {
            buttons.borrow_mut().clear();
            true
        });
        row
    }

    fn save_liked(&self) {
        player::write_liked(&player::data().join("liked.tsv"), &self.liked.borrow());
    }

    /// What can be done with an album or a list
    fn place_menu(&self) {
        let (songs, place) = (self.shown.borrow().playable.clone(), self.place.borrow().clone());
        let menu = gtk::column(2).class("player-menu");
        let next = songs.clone();
        self.menu_line(&menu, "Play Next", move |window| {
            if window.playing.borrow().is_none() {
                return window.play(next.clone(), 0, Shuffle::Off);
            }
            window.queue.borrow_mut().play_next(next.clone());
            window.prepare();
            window.toasts.add_toast("They come next.");
        });
        if place == Place::Quick {
            self.menu_line(&menu, "Empty the List", |window| {
                let old = window.quick.take();
                player::write_playlist(&quick_file(), &[]);
                window.show_place(false);
                let me = window.me.clone();
                window.toasts.add_toast_with("The quick list is empty.", "Undo", move || {
                    if let Some(window) = me.upgrade() {
                        player::write_playlist(&quick_file(), &old);
                        window.quick.replace(old.clone());
                        window.show_place(true);
                    }
                });
            });
        } else {
            let more = songs.clone();
            self.menu_line(&menu, "Add to the Quick List", move |window| {
                window.quick.borrow_mut().extend(more.iter().cloned());
                player::write_playlist(&quick_file(), &window.quick.borrow());
                window.toasts.add_toast("They are in the quick list.");
            });
        }
        if let Place::Playlist(file) = place {
            self.menu_line(&menu, "Show in Folder", move |window| window.show_folder(&file));
        } else {
            let (field, save) = (gtk::text_field("Name of a new playlist").hexpand(), gtk::button("Save"));
            let (name, name2, songs2) = (field.clone(), field.clone(), songs.clone());
            self.on_click(&save, move |window| window.save_playlist(&name.typed(), &songs));
            field.on("activate", {
                let me = self.me.clone();
                let name = name2.faint();
                move |_| {
                    if let (Some(window), Some(name)) = (me.upgrade(), name.get()) {
                        window.save_playlist(&name.typed(), &songs2);
                    }
                    true
                }
            });
            let _ = menu.clone().with(&gtk::row(6).with(&field).with(&save));
        }
        let button = self.head_save.clone();
        self.popup(&menu, &button, (f64::from(button.width()) / 2.0, f64::from(button.height())));
    }

    fn save_playlist(&self, name: &str, songs: &[PathBuf]) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Err(error) = ashlar_native::files::valid_name(name) {
            return self.toasts.add_toast(&error);
        }
        // Another one with this name stays.
        let file = ashlar_native::files::free_name(&player::own_folder(false).join("Playlists").join(format!("{name}.m3u8")));
        let worked = player::write_playlist(&file, songs);
        if let Some(menu) = &*self.menu.borrow() {
            menu.popdown();
        }
        self.toasts.add_toast(&if worked { format!("The playlist “{}” is saved.", player::stem(&file)) } else { "The playlist could not be saved.".into() });
        self.look_around();
    }

    fn show_folder(&self, path: &Path) {
        if let Err(error) = Command::new("/usr/local/bin/ashlar-stand-in").arg("show").arg(path).spawn() {
            self.toasts.add_toast(&format!("The folder cannot be shown: {error}."));
        }
    }

    // ---- What there is

    /// Reads the folders, and then what is new in them.
    fn look_around(&self) {
        if self.looking.replace(true) {
            return;
        }
        self.looked.set(Instant::now());
        self.wait.show(self.library.borrow().songs.is_empty());
        let tags = self.tags.borrow().clone();
        self.work(move || Library::look(&tags), |window, (library, unread)| {
            window.looking.set(false);
            window.wait.show(false);
            let quick = library.in_playlist(&quick_file());
            let other = {
                let old = window.library.borrow();
                old.songs != library.songs || old.videos != library.videos || old.stations != library.stations || old.playlists != library.playlists
            };
            window.quick.replace(quick);
            window.library.replace(library);
            if other || window.look.get().is_none() {
                window.show_place(true);
            }
            window.read_tags(unread);
        });
    }

    fn read_tags(&self, unread: Vec<(PathBuf, PathBuf)>) {
        /// ffprobe is started for each one, so a few at the same time
        const AT_ONCE: usize = 3;
        /// Then they are shown and saved.
        const PART: usize = 60;
        if unread.is_empty() {
            return;
        }
        self.looking.set(true);
        let mut rest = unread;
        let now = rest.split_off(rest.len().saturating_sub(PART));
        let read = move || {
            let parts: Vec<Vec<(PathBuf, PathBuf)>> = (0..AT_ONCE).map(|at| now.iter().skip(at).step_by(AT_ONCE).cloned().collect()).collect();
            let threads: Vec<_> = parts.into_iter().map(|part| std::thread::spawn(move || part.iter().map(|(root, path)| player::probe(root, path)).collect::<Vec<Song>>())).collect();
            threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect::<Vec<Song>>()
        };
        self.work(read, move |window, songs| {
            window.looking.set(false);
            window.tags.borrow_mut().extend(songs.iter().map(|song| (song.path.clone(), song.clone())));
            window.library.borrow_mut().learn(songs);
            // Those on a memory card that is not there are kept.
            player::write_tags(&player::data().join("tags.tsv"), window.tags.borrow().values());
            window.show_place(true);
            window.read_tags(rest);
        });
    }

    // ---- Playing

    fn play(&self, items: Vec<PathBuf>, first: usize, shuffle: Shuffle) {
        if items.is_empty() {
            return;
        }
        self.keep_place();
        // Films and stations stay in their order.
        let shuffle = if items.get(first).is_some_and(|path| kind_of(path) == Kind::Song) { shuffle } else { Shuffle::Off };
        self.queue.replace(Queue::new(items, first, shuffle, self.repeat.get(), random()));
        self.failures.set(0);
        let film = self.queue.borrow().now().is_some_and(|path| kind_of(path) == Kind::Video);
        self.load();
        if film {
            self.show_now(true);
        }
    }

    /// Begins with what the queue says.
    fn load(&self) {
        let Some(path) = self.queue.borrow().now().map(Path::to_path_buf) else { return self.stop() };
        let kind = kind_of(&path);
        if kind == Kind::Video && !self.ready.get() && self.film.borrow().is_some() && !self.waits_for_screen.get() {
            // The room for it is made when it is shown for the first time.
            self.waits_for_screen.set(true);
            self.show_now(true);
            if let Some(film) = &*self.film.borrow() {
                self.stage.show_page(film);
            }
            return;
        }
        self.next.replace(None);
        self.over.set(false);
        self.begins(path.clone());
        let (address, start) = {
            let playing = self.playing.borrow();
            let station = playing.as_ref().and_then(|playing| playing.station.as_ref()).and_then(|station| station.addresses.first());
            (station.map_or_else(|| path.clone(), PathBuf::from), if kind == Kind::Video { self.places.borrow().of(&path) } else { None })
        };
        let options = start.map(|at| format!("start={at:.1}")).unwrap_or_default();
        self.with_player(|player| {
            player.set("speed", "1");
            player.set("replaygain", if self.queue.borrow().shuffle() == Shuffle::Songs { "track" } else { "album" });
            player.set("vid", if kind == Kind::Video { "auto" } else { "no" });
            player.load(&address, "replace", &options);
            player.set("pause", "no");
        });
        if let Some(at) = start {
            let me = self.me.clone();
            self.toasts.add_toast_with(&format!("It goes on at {}.", player::time_text(at)), "From the Start", move || {
                if let Some(window) = me.upgrade() {
                    window.seek(0.0);
                }
            });
        }
    }

    /// Shows that this one plays now.
    fn begins(&self, path: PathBuf) {
        let kind = kind_of(&path);
        let known = self.library.borrow().song(&path).cloned().or_else(|| self.tags.borrow().get(&path).cloned());
        let fresh = known.is_none() && kind != Kind::Station;
        let mut song = known.unwrap_or_else(|| player::guess(Path::new("/nowhere"), &path));
        let station = if is_web(&path) {
            Some(Station { path: path.clone(), name: path.to_string_lossy().into_owned(), genre: String::new(), addresses: vec![path.to_string_lossy().into_owned()] })
        } else if kind == Kind::Station {
            player::station(&path)
        } else {
            None
        };
        if let Some(station) = &station {
            (song.title, song.artist) = (station.name.clone(), station.genre.clone());
        }
        let chapters = if kind == Kind::Video { player::chapters_beside(&path) } else { Vec::new() };
        self.playing.replace(Some(Playing { path: path.clone(), kind, song, station, address: 0, chapters, heard: false }));
        self.length.set(0.0);
        self.number.set(self.number.get() + 1);
        self.song_quality.set_text("");
        for (picture, size) in [(&self.small_cover, SMALL), (&self.cover, LARGE)] {
            match self.covers.of(&path, size).flatten() {
                Some(texture) => picture.set_picture(&texture),
                None => picture.no_picture(),
            }
        }
        if kind == Kind::Video
            && let Some(film) = &*self.film.borrow()
        {
            self.stage.show_page(film);
        } else {
            self.stage.show_page(&self.song_page);
        }
        for controls in self.controls.borrow().iter() {
            controls.times.show(kind != Kind::Station);
            controls.full.show(kind == Kind::Video);
            controls.words.show(kind == Kind::Video);
            set_marks(&controls.slider, &[]);
            controls.shuffle.show(kind == Kind::Song);
        }
        self.show_words();
        self.mark_rows();
        self.tick();
        if fresh {
            // It was opened from somewhere else, so nobody has read it yet.
            self.work(move || player::probe(path.parent().unwrap_or(Path::new("/")), &path), |window, read| {
                if let Some(playing) = window.playing.borrow_mut().as_mut().filter(|playing| playing.path == read.path) {
                    playing.song = read;
                }
                window.show_words();
            });
        }
    }

    fn show_words(&self) {
        let words = self.playing.borrow().as_ref().map(|playing| (playing.song.title.clone(), playing.song.about()));
        let (title, about) = words.clone().unwrap_or_default();
        [&self.song_title, &self.small_title].iter().for_each(|label| label.set_text(&title));
        [&self.song_about, &self.small_about].iter().for_each(|label| {
            label.set_text(&about);
            label.show(!about.is_empty());
        });
        self.small.show(words.is_some());
        self.name_window();
        self.tell();
    }

    /// Tells the desktop, and shows whether it plays.
    fn tell(&self) {
        let playing = self.playing.borrow();
        let plays = playing.is_some() && !self.paused.get();
        let icon = if plays { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" };
        self.small_play.set_button_icon(icon);
        self.controls.borrow().iter().for_each(|controls| controls.play.set_button_icon(icon));
        let watched = plays && self.is_now() && playing.as_ref().is_some_and(|playing| playing.kind == Kind::Video);
        if watched != self.awake.borrow().is_some() {
            self.awake.replace(watched.then(Awake::new).flatten());
        }
        let state = playing.as_ref().map(|playing| mpris::State {
            playing: plays,
            title: Some(playing.song.title.clone()),
            artist: playing.song.artist.clone(),
            album: playing.song.album.clone(),
            length: self.length.get(),
            number: self.number.get(),
        });
        mpris::tell(state.unwrap_or_default());
    }

    /// Gives mpv the next song already, so that there is no gap.
    fn prepare(&self) {
        let next = {
            let queue = self.queue.borrow();
            let song = |path: &&Path| kind_of(path) == Kind::Song;
            let ends = self.sleep.get() == Sleep::AtTheEnd;
            queue.now().filter(song).and(queue.next(true)).filter(song).filter(|_| !ends).map(Path::to_path_buf)
        };
        self.with_player(|player| {
            player.command(&["playlist-clear"]);
            if let Some(next) = &next {
                player.load(next, "append", "");
            }
        });
        self.next.replace(next);
    }

    fn heard(&self, news: News) {
        match news {
            News::Begins => {}
            News::Loaded => {
                let path = self.with_player(|player| player.get("path")).flatten().unwrap_or_default();
                let by_itself = self.over.replace(false) && self.next.borrow().as_ref().is_some_and(|next| next.to_string_lossy() == path);
                if by_itself && self.queue.borrow_mut().go_on(true) {
                    let now = self.queue.borrow().now().map(Path::to_path_buf);
                    now.into_iter().for_each(|now| self.begins(now));
                }
                self.failures.set(0);
                self.prepare();
                self.mark_chapters();
                self.tick();
            }
            News::Ended(None) => {
                self.over.set(true);
                let film = self.playing.borrow().as_ref().filter(|playing| playing.kind == Kind::Video).map(|playing| playing.path.clone());
                if let Some(film) = film {
                    self.places.borrow_mut().keep(&film, 0.0, 0.0);
                }
                if self.sleep.get() == Sleep::AtTheEnd {
                    self.sleep.set(Sleep::Off);
                    self.stop();
                } else if self.next.borrow().is_none() {
                    self.skip(true);
                }
            }
            News::Ended(Some(error)) => self.failed(&error),
            News::Is(name, value) => match name.as_str() {
                "pause" => {
                    self.paused.set(value.as_deref() == Some("yes"));
                    self.tell();
                    self.show_controls();
                }
                "duration" => {
                    self.length.set(value.and_then(|value| value.parse().ok()).unwrap_or(0.0));
                    self.tick();
                    self.tell();
                }
                "media-title" => self.station_says(value),
                "audio-params/samplerate" => self.show_quality(),
                "paused-for-cache" => {
                    if value.as_deref() == Some("yes") && self.playing.borrow().is_some() {
                        self.song_quality.set_text("Waiting for the network…");
                    } else {
                        self.show_quality();
                    }
                }
                _ => {}
            },
        }
    }

    /// Shows where the chapters begin. Those next to the film come before those inside of it.
    fn mark_chapters(&self) {
        let inside = self.with_player(Self::chapters_inside).unwrap_or_default();
        let length = self.with_player(|player| player.number("duration")).flatten().unwrap_or(0.0);
        let mut playing = self.playing.borrow_mut();
        let Some(playing) = playing.as_mut().filter(|playing| playing.kind == Kind::Video && length > 0.0) else { return };
        if playing.chapters.is_empty() && inside.len() > 1 {
            playing.chapters = inside;
        }
        playing.chapters.retain(|chapter| chapter.at < length - 2.0);
        let places: Vec<f64> = playing.chapters.iter().filter(|chapter| chapter.at > 1.0).map(|chapter| chapter.at / length).collect();
        self.controls.borrow().iter().for_each(|controls| set_marks(&controls.slider, &places));
    }

    fn next_chapter(&self) {
        let at = self.position();
        let next = self.playing.borrow().as_ref().and_then(|playing| {
            let next = player::chapter_at(&playing.chapters, at).map_or(0, |now| now + 1);
            playing.chapters.get(next).map(|chapter| chapter.at)
        });
        match next {
            Some(at) => self.seek(at),
            None => self.toasts.add_toast("There is no other chapter."),
        }
        self.show_controls();
    }

    /// Stations tell which song they play.
    fn station_says(&self, title: Option<String>) {
        {
            let mut playing = self.playing.borrow_mut();
            let Some(playing) = playing.as_mut() else { return };
            let Some(station) = &playing.station else { return };
            // Before it says something, mpv gives the end of the address.
            let says = title.map(|title| title.trim().to_string()).filter(|title| !title.is_empty() && !station.addresses.iter().any(|address| address.contains(title.as_str())));
            (playing.song.title, playing.song.artist, playing.song.album) = match says.filter(|title| *title != station.name) {
                Some(title) => match title.split_once(" - ") {
                    Some((artist, title)) => (title.trim().into(), artist.trim().into(), station.name.clone()),
                    None => (title, station.name.clone(), String::new()),
                },
                None => (station.name.clone(), station.genre.clone(), String::new()),
            };
        }
        self.show_words();
    }

    fn show_quality(&self) {
        let text = self.with_player(|player| {
            let get = |name| player.get(name).unwrap_or_default();
            player::quality(&get("audio-codec-name"), &get("audio-params/format"), player.number("audio-params/samplerate").unwrap_or(0.0))
        });
        self.song_quality.set_text(&text.unwrap_or_default());
    }

    fn failed(&self, error: &str) {
        // The one before was over, and this is the one that mpv went on with.
        if self.over.replace(false) && self.next.borrow_mut().take().is_some() && self.queue.borrow_mut().go_on(true) {
            let now = self.queue.borrow().now().map(Path::to_path_buf);
            now.into_iter().for_each(|now| self.begins(now));
        }
        let other = self.playing.borrow_mut().as_mut().and_then(|playing| {
            playing.address += 1;
            playing.station.as_ref()?.addresses.get(playing.address).cloned()
        });
        if let Some(address) = other {
            self.with_player(|player| player.load(Path::new(&address), "replace", ""));
            return;
        }
        let Some((name, station)) = self.playing.borrow().as_ref().map(|playing| (playing.song.title.clone(), playing.station.is_some())) else { return };
        eprintln!("ashlar-player: {name}: {error}");
        if station {
            self.toasts.add_toast(&format!("{name} does not answer. Is there a connection to the internet?"));
            return self.stop();
        }
        self.toasts.add_toast(&format!("“{name}” cannot be played."));
        self.failures.set(self.failures.get() + 1);
        // Not on and on through a list of which nothing can be played
        if self.failures.get() > 4 || self.repeat.get() == Repeat::One { self.stop() } else { self.skip(true) }
    }

    fn stop(&self) {
        self.keep_place();
        self.with_player(|player| player.command(&["stop"]));
        self.playing.replace(None);
        self.next.replace(None);
        self.queue.replace(Queue::default());
        self.small_time.show(false);
        self.show_words();
        self.mark_rows();
        if self.is_now() {
            self.fill_screen(false);
            self.show_now(false);
        }
    }

    fn toggle(&self) {
        if self.playing.borrow().is_some() {
            self.pause(!self.paused.get());
        }
    }

    fn pause(&self, pause: bool) {
        self.with_player(|player| player.set("pause", if pause { "yes" } else { "no" }));
        if pause {
            self.keep_place();
        }
    }

    fn skip(&self, by_itself: bool) {
        self.keep_place();
        if self.queue.borrow_mut().go_on(by_itself) {
            self.load();
        } else if by_itself {
            self.stop();
        }
    }

    /// Back to its start, or soon after that to the one before
    fn skip_back(&self) {
        let at = self.position();
        let station = self.playing.borrow().as_ref().is_some_and(|playing| playing.kind == Kind::Station);
        if at > 4.0 && !station || !self.queue.borrow_mut().go_back() {
            return self.seek(0.0);
        }
        self.load();
    }

    fn position(&self) -> f64 {
        self.with_player(|player| player.number("time-pos")).flatten().unwrap_or(0.0).max(0.0)
    }

    fn seek(&self, to: f64) {
        self.with_player(|player| player.command(&["seek", &format!("{:.2}", to.max(0.0)), "absolute"]));
        self.tick();
    }

    fn seek_by(&self, by: f64) {
        if self.length.get() > 0.0 {
            self.with_player(|player| player.command(&["seek", &format!("{by:.2}"), "relative+exact"]));
            self.show_controls();
        }
    }

    /// Remembers where a video is.
    fn keep_place(&self) {
        self.saved.set(Instant::now());
        let film = self.playing.borrow().as_ref().filter(|playing| playing.kind == Kind::Video).map(|playing| playing.path.clone());
        let at = self.position();
        // While it is being opened it has no place yet.
        if let Some(film) = film.filter(|_| self.length.get() > 0.0 && at > 0.0) {
            self.places.borrow_mut().keep(&film, at, self.length.get());
        }
    }

    /// Twice a second: the time, and what has to happen after a while
    fn tick(&self) {
        if let Sleep::At(when) = self.sleep.get()
            && Instant::now() >= when
        {
            self.sleep.set(Sleep::Off);
            self.pause(true);
        }
        let Some((kind, heard, path)) = self.playing.borrow().as_ref().map(|playing| (playing.kind, playing.heard, playing.path.clone())) else { return };
        let (at, length) = (self.position(), self.length.get());
        let part = if length > 0.0 { (at / length).clamp(0.0, 1.0) } else { 0.0 };
        let words = self.playing.borrow().as_ref().map(|playing| {
            let chapter = player::chapter_at(&playing.chapters, at).map(|at| chapter_name(&playing.chapters, at));
            [Some(playing.song.title.clone()), chapter].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        });
        self.quiet.set(true);
        for controls in self.controls.borrow().iter() {
            controls.slider.set_slider(part);
            controls.words.set_text(words.as_deref().unwrap_or_default());
            controls.now.set_text(&player::time_text(at));
            controls.length.set_text(&if length > 0.0 { player::time_text(length) } else { String::new() });
        }
        self.quiet.set(false);
        self.small_time.show(kind != Kind::Station);
        self.small_time.set_meter(part);
        if kind == Kind::Song && !heard && length > 0.0 && at >= COUNTS.min(length * 0.8) {
            if let Some(playing) = self.playing.borrow_mut().as_mut() {
                playing.heard = true;
            }
            {
                let mut liked = self.liked.borrow_mut();
                let one = liked.entry(path).or_default();
                one.plays += 1;
                one.last = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
            }
            self.save_liked();
        }
        if kind == Kind::Video && !self.paused.get() && self.saved.get().elapsed() > Duration::from_secs(15) {
            self.keep_place();
        }
    }

    // ---- The page with what plays

    fn build_now(&self) -> Object {
        let cover = gtk::overlay(&window::area()).class("player-now-cover").vexpand().hexpand();
        cover.add_overlay(&self.cover);
        let words = gtk::column(3).with(&self.song_title).with(&self.song_about).with(&self.song_quality);
        let song = self.song_page.clone().class("player-song").with(&cover).with(&words);
        self.stage.add_page(&song);

        let below = self.build_controls(false);
        let floating = self.build_controls(true);
        floating.show(false);
        self.stage_layers.add_overlay(&floating.clone().valign(Align::End));
        let more = window::menu_popover(&self.stage_layers).class("player-popover");
        self.more.replace(Some(more));

        let click = gtk::click_gesture();
        click.on("released", self.handler(|window, values| {
            window.tapped(values[1].int(), values[2].double());
        }));
        self.stage.add_controller(click);
        let pointer = window::pointer_controller();
        let last = Cell::new((-1.0, -1.0));
        pointer.on("motion", self.handler(move |window, values| {
            let at = (values[1].double(), values[2].double());
            // GTK also tells it when something below the pointer changes.
            if last.replace(at) != at && last.get().0 >= 0.0 && window.full.get() {
                window.show_controls();
            }
        }));
        self.stage_layers.add_controller(pointer);
        gtk::column(0).with(&self.stage_layers).with(&below)
    }

    fn build_controls(&self, floats: bool) -> Object {
        let (now, length) = (gtk::label("0:00").class("player-time"), gtk::label("").class("player-time"));
        let slider = gtk::slider(0.0, 1.0, 0.001, 0.0).hexpand();
        slider.on("value-changed", {
            let (me, own) = (self.me.clone(), slider.faint());
            move |_| {
                if let (Some(window), Some(slider)) = (me.upgrade(), own.get())
                    && !window.quiet.get()
                    && window.length.get() > 0.0
                {
                    window.seek(slider.slider_value() * window.length.get());
                    window.show_controls();
                }
                true
            }
        });
        let words = gtk::label("").class("player-words").left().cut_off();
        let times = gtk::row(10).with(&now).with(&slider).with(&length);
        let button = |icon: &str, about: &str, call: fn(&Window)| {
            let button = flat(icon, about);
            self.on_click(&button, call);
            button
        };
        let shuffle = button("media-playlist-shuffle-symbolic", "", |window| {
            window.set_shuffle(match window.shuffle.get() {
                Shuffle::Off => Shuffle::Songs,
                Shuffle::Songs => Shuffle::Albums,
                Shuffle::Albums => Shuffle::Off,
            });
        });
        let back = button("media-skip-backward-symbolic", "The one before", Window::skip_back);
        let rewind = button("media-seek-backward-symbolic", "10 seconds back (←)", |window| window.seek_by(-SKIP));
        let play = button("media-playback-pause-symbolic", "Play or pause (space bar)", Window::toggle).class("player-play");
        let forward = button("media-seek-forward-symbolic", "10 seconds on (→)", |window| window.seek_by(SKIP));
        let next = button("media-skip-forward-symbolic", "The next one", |window| window.skip(false));
        let repeat = button("media-playlist-repeat-symbolic", "", |window| {
            window.set_repeat(match window.repeat.get() {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            });
        });
        let full = button(if floats { "view-restore-symbolic" } else { "view-fullscreen-symbolic" }, "The whole screen (F)", |window| window.fill_screen(!window.full.get()));
        let more = flat("view-more-symbolic", "Sleep timer, speed, subtitles and more");
        let from = more.faint();
        self.on_click(&more, move |window| {
            if let Some(button) = from.get() {
                window.more_menu(&button);
            }
        });
        let buttons = [&shuffle, &back, &rewind, &play, &forward, &next, &repeat, &full, &more].into_iter();
        let buttons = buttons.fold(gtk::row(4).halign(Align::Center), |row, button| row.with(&button.clone().valign(Align::Center)));
        let all = gtk::column(2).class("player-controls").with(&words).with(&times).with(&buttons);
        all.set_class("floating", floats);
        self.controls.borrow_mut().push(Controls { all: all.clone(), now, length, slider, play, shuffle, repeat, full, times, words });
        all
    }

    fn set_shuffle(&self, shuffle: Shuffle) {
        self.shuffle.set(shuffle);
        self.queue.borrow_mut().set_shuffle(shuffle);
        self.prepare();
        self.show_order();
        self.save_choices();
    }

    fn set_repeat(&self, repeat: Repeat) {
        self.repeat.set(repeat);
        self.queue.borrow_mut().repeat = repeat;
        self.prepare();
        self.show_order();
        self.save_choices();
    }

    fn show_order(&self) {
        let (shuffle, mixed) = match self.shuffle.get() {
            Shuffle::Off => ("In their order. Tap to shuffle songs.", false),
            Shuffle::Songs => ("Songs are shuffled. Tap to shuffle albums.", true),
            Shuffle::Albums => ("Albums are shuffled. Tap for their order.", true),
        };
        let (icon, repeat, again) = match self.repeat.get() {
            Repeat::Off => ("media-playlist-repeat-symbolic", "Ends after the last one. Tap to repeat all.", false),
            Repeat::All => ("media-playlist-repeat-symbolic", "All are repeated. Tap to repeat one.", true),
            Repeat::One => ("media-playlist-repeat-song-symbolic", "This one is repeated. Tap to end that.", true),
        };
        for controls in self.controls.borrow().iter() {
            controls.shuffle.set_tooltip(shuffle);
            controls.shuffle.set_class("on", mixed);
            controls.shuffle.set_button_icon(if self.shuffle.get() == Shuffle::Albums { "media-optical-symbolic" } else { "media-playlist-shuffle-symbolic" });
            controls.repeat.set_button_icon(icon);
            controls.repeat.set_tooltip(repeat);
            controls.repeat.set_class("on", again);
        }
    }

    /// Some of these: each a button, the chosen one in the color of the theme
    fn choices(&self, menu: &Object, name: &str, all: Vec<(String, bool, Box<dyn Fn(&Window)>)>) {
        let row = window::wrapping_row(4);
        for (text, chosen, call) in all {
            let button = gtk::button(&text);
            button.set_class("suggested-action", chosen);
            self.on_click(&button, move |window| {
                if let Some(menu) = &*window.more.borrow() {
                    menu.popdown();
                }
                call(window);
            });
            let _ = row.clone().wrap(&button);
        }
        let _ = menu.clone().with(&gtk::label(name).class("dim-label").left()).with(&row);
    }

    fn more_menu(&self, button: &Object) {
        let Some((path, kind, chapters)) = self.playing.borrow().as_ref().map(|playing| (playing.path.clone(), playing.kind, playing.chapters.clone())) else { return };
        let Some(player) = self.player.borrow().clone() else { return };
        let menu = gtk::column(6).class("player-menu").class("wide");
        if kind == Kind::Song {
            let _ = menu.clone().with(&self.stars(&path));
        }
        let sleep = self.sleep.get();
        let mut times: Vec<(String, bool, Box<dyn Fn(&Window)>)> = vec![("Off".into(), sleep == Sleep::Off, Box::new(|window| window.set_sleep(Sleep::Off)))];
        for minutes in [15, 30, 60] {
            times.push((format!("{minutes} min"), false, Box::new(move |window| window.set_sleep(Sleep::At(Instant::now() + Duration::from_secs(minutes * 60))))));
        }
        if kind != Kind::Station {
            times.push(("At the end".into(), sleep == Sleep::AtTheEnd, Box::new(|window| window.set_sleep(Sleep::AtTheEnd))));
        }
        let left = match sleep {
            Sleep::At(when) => format!("Sleep timer: {} left", player::time_text(when.saturating_duration_since(Instant::now()).as_secs_f64())),
            _ => "Sleep timer".into(),
        };
        self.choices(&menu, &left, times);
        if kind != Kind::Station {
            let speed = player.number("speed").unwrap_or(1.0);
            let speeds = [0.75, 1.0, 1.25, 1.5, 2.0].map(|one| -> (String, bool, Box<dyn Fn(&Window)>) {
                (format!("{one}×"), (speed - one).abs() < 0.01, Box::new(move |window| _ = window.with_player(|player| player.set("speed", &one.to_string()))))
            });
            self.choices(&menu, "Speed", speeds.into());
        }
        if kind == Kind::Video {
            self.tracks(&menu, &player, "sub", "sid", "Subtitles");
            self.tracks(&menu, &player, "audio", "aid", "Sound");
            if chapters.len() > 1 {
                let list = gtk::column(2);
                let now = player::chapter_at(&chapters, self.position());
                for (number, at) in chapters.iter().map(|chapter| chapter.at).enumerate() {
                    let mark = if now == Some(number) { "▸ " } else { "" };
                    self.menu_line(&list, &format!("{mark}{}  {}", player::time_text(at), chapter_name(&chapters, number)), move |window| window.seek(at));
                }
                let _ = menu.clone().with(&gtk::label("Chapters").class("dim-label").left()).with(&gtk::list_scroller(&list, 190));
            }
        }
        if !is_web(&path) {
            self.menu_line(&menu, "Show in Folder", move |window| {
                window.fill_screen(false);
                window.show_folder(&path);
            });
        }
        self.menu_line(&menu, "Stop", Window::stop);
        let at = self.stage_layers.from_window(button, (f64::from(button.width()) / 2.0, 0.0));
        if let Some(popover) = &*self.more.borrow() {
            popover.popup_at(&menu, at.0 as i32, at.1 as i32);
        }
    }

    fn set_sleep(&self, sleep: Sleep) {
        self.sleep.set(sleep);
        self.prepare();
    }

    /// The languages to choose from, if there is a choice
    fn tracks(&self, menu: &Object, player: &Player, kind: &str, property: &'static str, name: &str) {
        let count = player.number("track-list/count").unwrap_or(0.0) as usize;
        let get = |at: usize, what: &str| player.get(&format!("track-list/{at}/{what}")).unwrap_or_default();
        let own: Vec<usize> = (0..count).filter(|at| get(*at, "type") == kind).collect();
        let subtitles = property == "sid";
        if own.len() < if subtitles { 1 } else { 2 } {
            return;
        }
        let any = own.iter().any(|at| get(*at, "selected") == "yes");
        let choose = move |id: String| -> Box<dyn Fn(&Window)> { Box::new(move |window| _ = window.with_player(|player| player.set(property, &id))) };
        let mut all = Vec::new();
        if subtitles {
            all.push(("Off".into(), !any, choose("no".into())));
        }
        for at in own {
            let words = [get(at, "title"), get(at, "lang")].into_iter().find(|text| !text.is_empty()).unwrap_or_else(|| format!("{name} {}", get(at, "id")));
            all.push((words.chars().take(28).collect(), get(at, "selected") == "yes", choose(get(at, "id"))));
        }
        self.choices(menu, name, all);
    }

    fn chapters_inside(player: &Player) -> Vec<Chapter> {
        let count = player.number("chapter-list/count").unwrap_or(0.0) as usize;
        let one = |at| Some(Chapter { at: player.number(&format!("chapter-list/{at}/time"))?, name: player.get(&format!("chapter-list/{at}/title")).unwrap_or_default() });
        (0..count.min(200)).filter_map(one).collect()
    }

    /// One tap shows the buttons, or stops the film for a moment; two at the sides go on or back.
    fn tapped(&self, times: i32, x: f64) {
        if self.playing.borrow().as_ref().is_none_or(|playing| playing.kind != Kind::Video) {
            return;
        }
        let tap = self.taps.get() + 1;
        self.taps.set(tap);
        if times < 2 {
            return self.later(280, move |window| {
                if window.taps.get() != tap {
                    return;
                }
                if !window.full.get() {
                    window.toggle();
                } else if window.floating_shown() && !window.paused.get() {
                    window.hide_controls();
                } else {
                    window.show_controls();
                }
            });
        }
        let part = x / f64::from(self.stage.width().max(1));
        if part < 0.33 {
            self.seek_by(-SKIP);
        } else if part > 0.67 {
            self.seek_by(SKIP);
        } else if times == 2 {
            self.fill_screen(!self.full.get());
        }
    }

    fn floating_shown(&self) -> bool {
        self.controls.borrow().get(1).is_some_and(|controls| controls.all.is_visible())
    }

    /// Shows them for a few seconds, while a film fills the screen.
    fn show_controls(&self) {
        if !self.full.get() {
            return;
        }
        if let Some(controls) = self.controls.borrow().get(1) {
            controls.all.show(true);
        }
        show_pointer(&self.stage_layers, true);
        let touched = self.touched.get() + 1;
        self.touched.set(touched);
        self.later(CONTROLS_MS, move |window| {
            let menu = window.more.borrow().as_ref().is_some_and(Object::is_visible);
            if window.touched.get() == touched && window.full.get() && !window.paused.get() && !menu {
                window.hide_controls();
            }
        });
    }

    fn hide_controls(&self) {
        if let Some(controls) = self.controls.borrow().get(1) {
            controls.all.show(false);
        }
        show_pointer(&self.stage_layers, false);
    }

    fn fill_screen(&self, on: bool) {
        if let Some(window) = &*self.window.borrow() {
            window.set_fullscreen(on);
        }
    }

    fn full_changed(&self) {
        let full = self.window.borrow().as_ref().is_some_and(Object::is_fullscreen);
        self.full.set(full);
        if let Some(frame) = &*self.frame.borrow() {
            frame.show_bar(!full);
        }
        self.stage_layers.set_class("whole", full);
        if let Some([below, floating]) = self.controls.borrow().get(..2) {
            below.all.show(!full);
            floating.all.show(full);
        }
        show_pointer(&self.stage_layers, true);
        self.show_controls();
    }

    // ---- The window

    fn is_now(&self) -> bool {
        self.now.get()
    }

    fn show_now(&self, now: bool) {
        let film = self.playing.borrow().as_ref().is_some_and(|playing| playing.kind == Kind::Video);
        self.now.set(now);
        self.find.show(!now);
        self.back.show(true);
        if now {
            if let Some(child) = self.now_page.borrow().as_ref() {
                self.pages.show_page(child);
            }
        } else {
            self.pages.show_page(&self.shelf_layers);
            self.show_place(true);
        }
        if film {
            // Nobody sees it on the other page, but it can still be heard.
            self.with_player(|player| player.set("vid", if now { "auto" } else { "no" }));
        }
        self.name_window();
        self.tell();
    }

    fn name_window(&self) {
        let title = self.playing.borrow().as_ref().map(|playing| playing.song.title.clone());
        let title = title.unwrap_or_else(|| "Player".into());
        self.title.set_text(if self.is_now() { &title } else { "Player" });
        if let Some(window) = &*self.window.borrow() {
            window.set_title(&title);
        }
    }

    fn go_back(&self) {
        if self.is_now() {
            self.show_now(false);
        } else if !self.search.typed().is_empty() {
            self.search.clear_typed();
        } else {
            let tab = Self::tab_of(&self.place.borrow());
            self.go(Place::Tab(tab));
        }
    }

    fn open_search(&self) {
        let open = !self.search.is_visible();
        self.search.show(open);
        if open {
            self.search.focus();
        } else {
            self.search.clear_typed();
        }
    }

    fn pick(&self) {
        let me = self.me.clone();
        if let Some(window) = &*self.window.borrow() {
            window::pick_file(window, "Open a Song or Video", move |file| {
                if let Some(window) = me.upgrade() {
                    window.open(vec![file.to_string_lossy().into_owned()]);
                }
            });
        }
    }

    /// What was opened from somewhere else. One file brings the others of its folder with it.
    fn open(&self, asked: Vec<String>) {
        let asked: Vec<PathBuf> = asked.into_iter().filter(|word| !word.is_empty()).map(PathBuf::from).collect();
        let Some(first) = asked.first().cloned() else { return };
        if self.player.borrow().is_none() {
            return;
        }
        let library = self.library.borrow().clone();
        let find = move || -> (Vec<PathBuf>, usize) {
            let same = |folder: &Path, kind: Option<Kind>| {
                let entries = ashlar_native::files::list(folder, false, ashlar_native::files::Sort::Name).unwrap_or_default();
                let all = entries.into_iter().filter(|entry| !entry.folder).map(|entry| entry.path);
                all.filter(|path| player::kind_of(path).is_some_and(|own| kind.is_none_or(|kind| kind == own) && own != Kind::Playlist)).collect::<Vec<_>>()
            };
            if asked.len() > 1 {
                return (asked, 0);
            }
            if is_web(&first) {
                return (asked, 0);
            }
            if first.is_dir() {
                let all = same(&first, None);
                let kind = all.first().and_then(|path| player::kind_of(path));
                return (all.into_iter().filter(|path| player::kind_of(path) == kind).collect(), 0);
            }
            match player::kind_of(&first) {
                Some(Kind::Playlist) => (library.in_playlist(&first), 0),
                Some(kind) if kind != Kind::Station => {
                    let all = same(first.parent().unwrap_or(Path::new("/")), Some(kind));
                    match all.iter().position(|path| *path == first) {
                        Some(at) => (all, at),
                        None => (vec![first], 0),
                    }
                }
                _ => (vec![first], 0),
            }
        };
        self.work(find, |window, (all, at)| {
            if all.is_empty() {
                return window.toasts.add_toast("There is nothing in it that can be played.");
            }
            window.play(all, at, Shuffle::Off);
            window.show_now(true);
        });
    }

    /// Returns whether it was one of our keys.
    fn pressed(&self, key: u32) -> bool {
        const CONTROL: u32 = 4;
        const ALT: u32 = 8;
        let held = gtk::modifiers();
        if held & CONTROL != 0 {
            match char::from_u32(key).map(|key| key.to_ascii_lowercase()) {
                Some('f') if !self.is_now() => self.open_search(),
                Some('o') => self.pick(),
                _ => return false,
            }
            return true;
        }
        let typing = self.window.borrow().as_ref().is_some_and(Object::is_typing);
        if key == 0xff1b && !typing {
            if self.full.get() {
                self.fill_screen(false);
            } else if self.back.is_visible() {
                self.go_back();
            }
            return true;
        }
        if held & ALT != 0 || typing || self.playing.borrow().is_none() {
            return false;
        }
        match key {
            0x20 => self.toggle(),
            0xff51 if self.is_now() => self.seek_by(-SKIP),
            0xff53 if self.is_now() => self.seek_by(SKIP),
            // As in Ember OS
            0xff54 if self.is_now() => self.seek_by(-60.0),
            0xff52 if self.is_now() => self.seek_by(60.0),
            0x63 | 0x43 if self.is_now() => self.next_chapter(),
            0x6e | 0x4e => self.skip(false),
            0x70 | 0x50 => self.skip_back(),
            0x66 | 0x46 | 0xffc8 if self.is_now() => self.fill_screen(!self.full.get()),
            _ => return false,
        }
        true
    }

    fn key(&self, press: Press) {
        match press {
            Press::Raise => app::bring_forward(ID),
            Press::Quit => {
                if let Some(window) = &*self.window.borrow() {
                    self.ends();
                    app::close(window);
                }
            }
            Press::Next => self.skip(false),
            Press::Previous => self.skip_back(),
            Press::Pause | Press::Stop => self.pause(true),
            Press::Play => self.pause(false),
            Press::PlayPause => self.toggle(),
            Press::Skip(by) => self.seek_by(by),
            Press::SeekTo(at) => self.seek(at),
        }
    }

    fn ends(&self) {
        self.keep_place();
    }
}

pub fn run(line: UnixListener, asked: Vec<String>) {
    let player = Window::new();
    let works = player.begin_player();
    let content = player.build();
    let window = window::window("Player", 1000, 700).size(360, 300);
    let bar = window::header_bar(&player.title);
    player.on_click(&player.back, Window::go_back);
    player.on_click(&player.find, Window::open_search);
    let open = gtk::icon_button("folder-open-symbolic").tooltip("Open a song or video (Ctrl+O)").never_focused();
    player.on_click(&open, Window::pick);
    bar.at_start(&player.back);
    bar.at_start(&player.find);
    bar.at_end(&open);
    let frame = window::below_bar(&bar, &content);
    window.set_content(&frame);
    player.frame.replace(Some(frame));
    player.window.replace(Some(window.clone()));
    window.on("notify::fullscreened", player.handler(|player, _| player.full_changed()));
    window.on("notify::is-active", player.handler(|player, _| {
        let active = player.window.borrow().as_ref().is_some_and(Object::is_active);
        if active && player.looked.get().elapsed() > Duration::from_secs(20) {
            player.look_around();
        }
    }));
    let (keys, me) = (gtk::key_controller(), player.me.clone());
    keys.on("key-pressed", move |values| me.upgrade().is_some_and(|player| player.pressed(values[1].uint())));
    window.add_controller(keys);
    window.fills_upright_screen();
    let me = player.me.clone();
    window.on("close-request", move |_| {
        if let Some(player) = me.upgrade() {
            player.ends();
        }
        false // The one of `ends_with` has to come, too: it ends the program.
    });
    app::ends_with(&window);

    player.show_order();
    player.show_words();
    player.look_around();
    player.show_place(false);
    player.every(500, |player| {
        if player.playing.borrow().is_some() && !player.paused.get() {
            player.tick();
        }
    });
    let (me, at) = (player.me.clone(), player.me.clone());
    mpris::start(
        move |press| {
            if let Some(player) = me.upgrade() {
                player.key(press);
            }
        },
        move || at.upgrade().map_or(0.0, |player| player.position()),
    );
    let me = player.me.clone();
    app::when_asked(line, move |asked| {
        if let Some(player) = me.upgrade() {
            player.open(asked);
        }
    });
    window.present();
    if works {
        player.open(asked);
    } else {
        let me = player.me.clone();
        player.toasts.add_toast_with("The player needs the package mpv, which was removed.", "App Store", move || {
            if let Some(player) = me.upgrade()
                && let Err(error) = Command::new("/usr/local/bin/ashlar-store").args(["--category", "Media"]).spawn()
            {
                player.toasts.add_toast(&format!("The App Store does not open: {error}."));
            }
        });
    }
    gtk::run_main_loop();
    player.ends();
}
