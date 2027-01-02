//! What the App Store says about apps that Flathub does not know: AI tools, Wilson's own apps, what comes with AshlarOS,
//! and some Arch packages. The texts are part of the program, so they show without internet, too.
//!
//! Only say what the maker's page says. Prices and models change too often to be written down here.

pub struct About {
    pub id: &'static str,
    pub developer: &'static str,
    pub website: &'static str,
    /// Paragraphs, with "• " before the points of a list
    pub text: &'static str,
    /// What somebody has to have before it is of use, "" for nothing
    pub needs: &'static str,
}

const ACCOUNT: &str = "An account with its maker, and internet. It asks you to sign in when it first opens.";
const ANY_AI: &str = "Internet, and an account or key of an AI provider. You choose it when it first opens.";

const fn app(
    id: &'static str,
    developer: &'static str,
    website: &'static str,
    text: &'static str,
    needs: &'static str,
) -> About {
    About { id, developer, website, text, needs }
}

pub fn about(id: &str) -> Option<&'static About> {
    ABOUT.iter().find(|app| app.id == id)
}

const ABOUT: &[About] = &[
    // ---- Wilson's own
    app(
        "calculator",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/meridian-calculator",
        "A calculator with functions and graphs, made after Meridian.\n\n\
         • Sums with brackets, powers, roots, percent, sine, logarithm and more, in degrees or radians\n\
         • Shows the result while you type, and keeps a history\n\
         • Up to four graphs: drag to move, pinch to zoom, tap to read a value\n\
         • A table of values\n\
         • Follows your color theme, upright, sideways or beside another window",
        "",
    ),
    app(
        "notepad",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "A simple editor for plain text.\n\n\
         • Opens text files from the file manager\n\
         • Find, undo and redo, and the size of the letters\n\
         • Counts lines, words and characters\n\
         • Asks before it closes a text that is not saved",
        "",
    ),
    app(
        "ashlar-terminal",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "A terminal made for AshlarOS, one pane of frosted glass.\n\n\
         • Tabs, and a button to close each\n\
         • Hold a finger on a word to choose it, move on to choose more, and copy it from the menu\n\
         • Two fingers make the letters larger or smaller\n\
         • Opens links, finds text, and follows Day and Night Mode\n\
         • Shift+Enter begins a new line in Claude Code and other AI chats\n\n\
         It shows its text with VTE, the library of GNOME's terminal.",
        "",
    ),
    app(
        "ashlar-pictures",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "Looks at photos and other pictures.\n\n\
         • Swipe for the next one in the folder, pinch or tap twice to come closer\n\
         • Turns them, fills the whole screen, and plays moving GIFs\n\
         • Copies a picture, or makes it the background of the desktop\n\
         • What is deleted goes to the trash, with Undo",
        "",
    ),
    app(
        "ashlar-player",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "Plays your music, your videos and internet radio. Made after the music and video players of Ember OS.\n\n\
         • Albums with their covers, artists, genres, folders and playlists\n\
         • Plays albums without a gap, and shuffles songs or whole albums\n\
         • Goes on with a video where you stopped, with chapters and subtitles\n\
         • Tap twice at the side of a video for 10 seconds back or on\n\
         • Sleep timer, stars, and lists of what you hear most\n\n\
         Songs belong into the folder Music and videos into Videos, also on a memory card.",
        "",
    ),
    app(
        "ashlar-files",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "A file manager made for AshlarOS, for fingers and for the mouse.\n\n\
         • Tap to open, hold to choose; with a mouse, click to choose and double-click to open\n\
         • Copy, move and rename, and undo it again\n\
         • Never overwrites a file by itself: it asks, and what is replaced goes to the trash\n\
         • A trash that puts everything back where it was\n\
         • USB drives and memory cards, search, and small pictures of your photos\n\n\
         Which app opens folders is chosen in Settings › Apps & AI.",
        "",
    ),
    app(
        "felt-solitaire",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/felt-solitaire",
        "Classic Klondike solitaire, made for this device.\n\n\
         • Drag a card, or tap it to send it where it fits\n\
         • Draw one card or three\n\
         • A daily deal that is the same for everybody that day\n\
         • Undo and hints\n\
         • The game is saved after every move, so you can stop at any time\n\
         • Follows your color theme, upright, sideways or beside another window",
        "",
    ),
    app(
        "tic-tac-toe",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/tic-tac-toe",
        "Three in a row, against the device or with somebody next to you.\n\n\
         • Three levels, from easy to unbeatable\n\
         • Two players on one tablet\n\
         • Keeps the score\n\
         • \"Play online\" opens the web version, to play with somebody elsewhere",
        "",
    ),
    app(
        "tic-tac-toe-online",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/tic-tac-toe",
        "The web version of Tic-Tac-Toe, for a game with somebody on another device. One of you starts a game and gives the \
         other its code.",
        "Internet while you play online.",
    ),
    app(
        "hex-isle-3d",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/hex-isle-3d",
        "A board game on an island in 3D. Gather timber, clay, grain, wool and stone, build roads, settlements and cities, \
         and be the first to reach 10 victory points.\n\n\
         • Alone against three computer players\n\
         • Two to four people who pass the tablet around\n\
         • Online, with a code for the room\n\
         • Trade with the bank and with other players\n\
         • Drag to move the map, two fingers to turn and zoom it",
        "Internet only for online games.",
    ),
    app(
        "aetherwake",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/Aetherwake",
        "A space shooter seen from above. Clear wave after wave, and choose an upgrade for your ship between them: faster \
         guns, shields, shots that follow their target, and more.\n\n\
         • Two thumb sticks on the screen: the left one moves, the right one aims\n\
         • Also with a keyboard and mouse, or a controller\n\
         • Keeps your best scores on this device",
        "Internet when it opens.",
    ),
    app(
        "manna-and-milk",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/manna-and-milk",
        "A calm Christian learning app for little ones: letters, numbers, shapes and colors, one at a time and spoken aloud. \
         No timers, no scores and no ads.\n\n\
         Hold the sun to open the page for grown-ups, with the sound, the range of numbers, and light or dark.\n\n\
         This is a beta version.",
        "",
    ),
    app(
        "stencil",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/stencil",
        "Makes QR codes from a website, a note or a contact card. The code changes while you type.\n\n\
         • Your own colors, with a check that phones can still read the code\n\
         • Saves the code as a picture\n\
         • The codes are made on the tablet: what you type is not sent anywhere\n\n\
         This is a beta version.",
        "",
    ),
    app(
        "army-whtr",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/us-army-height-waist-calculator",
        "Works out the waist-to-height ratio from your height and three tape measurements, says whether it is within the U.S. \
         Army standard, and fills in a DA Form 5500 worksheet.\n\n\
         This app is unofficial. It is not from the U.S. Army, and the official measurement is the one that counts.",
        "Internet when it opens.",
    ),
    app(
        "brightguard",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/emberos/tree/main/games/brightguard",
        "A role-playing world in 2D, for you alone or for up to six people. Six jobs that each grow on their own and add \
         their skills together, six places to explore, and animals to ride.\n\n\
         • Alone, it needs no network\n\
         • Together, one player holds the world and the others on the same network join it. There is no server\n\
         • Your character is saved on your own device and comes along into a friend's world\n\
         • Play with your fingers, a keyboard or a controller",
        "It is downloaded the first time you open it.",
    ),
    app(
        "emberos",
        "Wilson Samiano",
        "https://wilsonsamiano.github.io/emberos/",
        "Your retro games in one place, from more than 30 systems, with box art, search, favorites and the games you played \
         last. It is the launcher of Ember OS, the system for Anbernic handhelds, made to fit this tablet.\n\n\
         • Swipe to move, tap to open, hold for more options\n\
         • Buttons drawn on the screen in games, or a controller\n\
         • Fast-forward, rewind, cheats and quick resume\n\
         • A few games are built in",
        "It is downloaded the first time you open it. You add your own game files: none come with it.",
    ),
    // ---- Comes with AshlarOS
    app(
        "localsend",
        "Tien Do Nam and others",
        "https://localsend.org/",
        "Sends photos, files and text to phones, tablets and computers nearby. Nothing goes over the internet, and nobody \
         needs an account.\n\n\
         • Works with iPhone, iPad, Android, Windows, Mac and Linux\n\
         • Open LocalSend on both devices, choose what to send, and tap the other device",
        "Both devices on the same Wi-Fi.",
    ),
    app(
        "brave",
        "Brave Software",
        "https://brave.com/",
        "A web browser that blocks ads and trackers. In AshlarOS it comes without its extras: rewards, wallet, news and the \
         AI chat are switched off. Sync and the password manager work as usual.\n\n\
         To bring your bookmarks and passwords from another device, open Settings › Sync in Brave.",
        "It is downloaded the first time you open it.",
    ),
    app(
        "files",
        "The Xfce team",
        "https://docs.xfce.org/xfce/thunar/start",
        "Another file manager, next to Ashlar Files. Copy, move, rename and delete files, and open USB drives and memory cards. It \
         is light, and opens quickly.",
        "",
    ),
    app(
        "terminal",
        "Daniel Eklöf",
        "https://codeberg.org/dnkl/foot",
        "A light and fast terminal (Foot), for typing commands. The AI tools that run in the terminal open in it, too. Its \
         colors follow Day Mode and Night Mode.",
        "",
    ),
    app(
        "airborne",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/ashlar-os",
        "Talk to your device. Airborne turns what you say into text on the device itself, and gives it to an AI you already \
         have an account with, which can also do things on the screen for you.\n\n\
         • It listens only after a tap, unless you switch on Hands-free\n\
         • It never listens while the tablet is locked\n\
         • Simple requests, such as opening an app, need no AI",
        "An account with one of the AIs it works with, for more than simple requests.",
    ),
    app(
        "mpv",
        "The mpv community",
        "https://mpv.io/",
        "Plays almost any video or music file, and needs little memory and battery. Open a file from Files, or drop it on the \
         window.",
        "",
    ),
    app(
        "imv",
        "The imv developers",
        "https://sr.ht/~exec64/imv/",
        "A quick and simple picture viewer. Open a picture from Files to see it.",
        "",
    ),
    // ---- AI apps with a window
    app(
        "ai.storyteller.artcraft-launcher",
        "Storytell",
        "https://github.com/storytold/craft-launcher",
        "One place to install, update and open the Craft apps, for photos, video, sound, documents, 3D and more. Choose an app \
         in the launcher, and it downloads and opens it.",
        "Room for the apps you choose. Those with AI can also need an account.",
    ),
    app(
        "ember-flasher",
        "Wilson Samiano",
        "https://github.com/wilsonsamiano/emberos",
        "Writes Ember OS, or an image file of your own, to a memory card or USB stick, and reads it back to check it. For an \
         ISO file, press and hold it in Files and choose Open with Ember Flasher.\n\n\
         Everything on the card or stick is erased. Check that you have chosen the right one.",
        "A memory card or USB stick. Writing asks for your PIN or face.",
    ),
    app(
        "claude-desktop",
        "Anthropic",
        "https://claude.com/download",
        "Claude in a window of its own: chat with it, give it longer tasks in Cowork, and write programs with Claude Code.\n\n\
         The version for Linux is a beta.",
        ACCOUNT,
    ),
    app(
        "chatgpt-desktop",
        "OpenAI",
        "https://chatgpt.com/download/",
        "ChatGPT in a window of its own, with Codex, the assistant for writing programs, built in.\n\n\
         The version for Linux is a preview.",
        ACCOUNT,
    ),
    app(
        "antigravity",
        "Google",
        "https://antigravity.google/",
        "Gives work to Gemini agents and shows what they are doing. They plan a task, carry it out, and check the result. For \
         writing code yourself with their help, there is also Antigravity IDE.",
        "A Google account and internet.",
    ),
    app(
        "antigravity-ide",
        "Google",
        "https://antigravity.google/",
        "A code editor in which Gemini agents work beside you: they write, run and check code while you watch or edit.",
        "A Google account and internet.",
    ),
    app(
        "cursor",
        "SpaceX Super Intelligence",
        "https://grok.com/product/build",
        "The coding app that used to be called Cursor. Plan in shared projects, run coding agents in the Agents Window or \
         in the cloud, and edit code in the built-in IDE.",
        ACCOUNT,
    ),
    app(
        "grok-bot",
        "SpaceX Super Intelligence",
        "https://grok.com/product/bot",
        "Always-on AI teammates in a desktop app. Give each Bot its own job, let it sign in to your apps and websites, \
         and come back to finished work.",
        ACCOUNT,
    ),
    app(
        "kiro",
        "Amazon Web Services",
        "https://kiro.dev/",
        "A code editor that plans first: it turns your idea into a description and a list of tasks, and then builds it step by \
         step.",
        ACCOUNT,
    ),
    app(
        "devin-desktop",
        "Cognition",
        "https://devin.ai/desktop",
        "The code editor that used to be called Windsurf. Start agents on the device or in the cloud, follow them from one \
         place, and look over their work.",
        ACCOUNT,
    ),
    app(
        "warp",
        "Warp",
        "https://www.warp.dev/",
        "A terminal with an AI agent built in. Say what you want in your own words, and it finds the commands. Commands and \
         their answers are kept together in blocks that are easy to copy.",
        ACCOUNT,
    ),
    app(
        "msty",
        "Msty",
        "https://msty.ai/",
        "Chat with AI models from many providers, or with models that run on the device, and compare their answers side by \
         side.",
        "A key of an AI provider, or room for a model. Models on this device have to be small, and are slow.",
    ),
    app(
        "anythingllm",
        "Mintplex Labs",
        "https://anythingllm.com/",
        "Ask questions about your own documents. Add files or web pages to a workspace, and the AI answers from them. It can \
         work with models on the device or with online ones.",
        "About 2.8 GB of room. Models on this device have to be small, and are slow.",
    ),
    // ---- AI tools in the terminal
    app(
        "agy",
        "Google",
        "https://antigravity.google/",
        "Google's Gemini agent for the terminal. It reads your project, changes files \
         and runs commands.",
        "A Google account and internet.",
    ),
    app(
        "claude-code",
        "Anthropic",
        "https://code.claude.com/docs/en/overview",
        "Anthropic's assistant for writing programs. It reads your project, edits files, runs commands and works with Git. \
         Describe what you want in your own words.",
        ACCOUNT,
    ),
    app(
        "grok",
        "xAI",
        "https://x.ai/cli",
        "xAI's Grok as an assistant in the terminal. It plans, writes and changes code in your project.",
        ACCOUNT,
    ),
    app(
        "copilot-cli",
        "GitHub",
        "https://github.com/features/copilot/cli",
        "GitHub Copilot in the terminal. It works on your code, and knows your issues and pull requests on GitHub.",
        "A GitHub account with Copilot, and internet.",
    ),
    app(
        "cursor-agent",
        "Anysphere",
        "https://cursor.com/cli",
        "Cursor's agent without the editor. It makes changes to your project from the terminal.",
        ACCOUNT,
    ),
    app(
        "kimi-code",
        "Moonshot AI",
        "https://github.com/MoonshotAI/kimi-code",
        "Moonshot AI's assistant for writing programs, with its Kimi models.",
        ACCOUNT,
    ),
    app(
        "mistral-vibe",
        "Mistral AI",
        "https://github.com/mistralai/mistral-vibe",
        "A small, open-source assistant from Mistral for writing programs in the terminal.",
        ACCOUNT,
    ),
    app(
        "kiro-cli",
        "Amazon Web Services",
        "https://kiro.dev/cli/",
        "Kiro's agents in the terminal: they build from a description, and can repeat work with several steps.",
        ACCOUNT,
    ),
    app(
        "amp",
        "Amp",
        "https://ampcode.com/",
        "An agent for writing programs, meant for large projects. Conversations can be shared with others you work with.",
        ACCOUNT,
    ),
    app(
        "droid",
        "Factory",
        "https://factory.com/",
        "Factory's agent for writing, testing and reviewing programs from the terminal.",
        ACCOUNT,
    ),
    app(
        "junie",
        "JetBrains",
        "https://junie.jetbrains.com/",
        "The coding agent from the makers of IntelliJ IDEA and PyCharm, in the terminal.",
        ACCOUNT,
    ),
    app(
        "jules",
        "Google",
        "https://jules.google/",
        "Hands coding jobs to Google Jules, which works on them in the cloud, so the device stays free. You look over the \
         result when it is done.",
        "A Google account, a project on GitHub, and internet.",
    ),
    app(
        "goose",
        "Agentic AI Foundation",
        "https://github.com/aaif-goose/goose",
        "An open-source agent that does more than suggest code: it installs, runs, edits and tests. It works with any AI \
         provider, and can be given more abilities with extensions.",
        ANY_AI,
    ),
    app(
        "crush",
        "Charm",
        "https://github.com/charmbracelet/crush",
        "A colorful coding agent for the terminal. It works with many AI providers, and you can change the model in the middle \
         of a conversation.",
        ANY_AI,
    ),
    app(
        "aider",
        "Paul Gauthier",
        "https://aider.chat/",
        "Write programs together with an AI. Aider changes the files you name, and saves every change in Git, so each one can \
         be undone.",
        ANY_AI,
    ),
    app(
        "cline",
        "Cline",
        "https://cline.bot/",
        "An open-source coding agent. It plans with you first, then changes files and runs commands with your permission.",
        ANY_AI,
    ),
    app(
        "kilo",
        "Kilo Code",
        "https://kilo.ai/",
        "An open-source coding agent with hundreds of models to choose from, through Kilo or with your own key.",
        ANY_AI,
    ),
    app(
        "continue-cli",
        "Continue",
        "https://docs.continue.dev/cli/overview",
        "An open-source coding agent for the terminal that you can set up with your own models and rules.",
        ANY_AI,
    ),
    app(
        "auggie",
        "Augment Code",
        "https://docs.augmentcode.com/cli/overview",
        "Augment Code's agent in the terminal. It looks through the whole project to find what matters for a task.",
        ACCOUNT,
    ),
    app(
        "pi-agent",
        "Earendil Works",
        "https://github.com/earendil-works/pi",
        "A small coding agent that stays out of the way. It starts with a few tools, and you add what you need.",
        ANY_AI,
    ),
    app(
        "letta-code",
        "Letta",
        "https://github.com/letta-ai/letta-code",
        "A coding agent that remembers. What it learns about you and your project is still there in the next conversation.",
        ANY_AI,
    ),
    app(
        "forgecode",
        "Tailcall",
        "https://forgecode.dev/",
        "A coding agent for the terminal that works with many AI providers.",
        ANY_AI,
    ),
    app(
        "nanocoder",
        "Nano Collective",
        "https://github.com/Nano-Collective/nanocoder",
        "An open coding agent made by a community instead of a company. Your code stays on your device, and you bring your own \
         model, online or on your own computer.",
        ANY_AI,
    ),
    app(
        "qoder-cli",
        "Qoder",
        "https://qoder.com/cli",
        "Qoder's agent in the terminal. It writes and reviews code, and points out problems.",
        ACCOUNT,
    ),
    app(
        "codebuddy",
        "Tencent",
        "https://www.codebuddy.ai/cli",
        "Tencent's coding agent for the terminal.",
        ACCOUNT,
    ),
    app(
        "iflow",
        "iFlow",
        "https://github.com/iflow-ai/iflow-cli",
        "An agent for the terminal that works with Chinese AI models. It looks through projects, writes code, and does longer \
         tasks.",
        ACCOUNT,
    ),
    app(
        "abacus-cli",
        "Abacus.AI",
        "https://desktop.abacus.ai/",
        "A coding agent for the terminal, with models from many makers on one plan.",
        ACCOUNT,
    ),
    app(
        "coderabbit",
        "CodeRabbit",
        "https://www.coderabbit.ai/cli",
        "Looks over changes to your code before you save them in Git, and explains line by line what could go wrong.",
        ACCOUNT,
    ),
    app(
        "openclaw",
        "The OpenClaw project",
        "https://openclaw.ai/",
        "A personal assistant that you write to from the chat apps you already use, and that does things on this device for \
         you.\n\n\
         It can read files and run commands by itself. Be careful about who can write to it, and what you give it access to.",
        ANY_AI,
    ),
    app(
        "ccusage",
        "ryoppippi",
        "https://ccusage.com/",
        "Shows how much your coding agents have used, by day, month or conversation. It reads the records they keep on the \
         device.",
        "A coding agent that you have used on this device, such as Claude Code.",
    ),
    app(
        "codex",
        "OpenAI",
        "https://github.com/openai/codex",
        "OpenAI's coding agent for the terminal. It reads your project, changes files and runs commands.",
        ACCOUNT,
    ),
    app(
        "qwen-code",
        "Alibaba (Qwen)",
        "https://github.com/QwenLM/qwen-code",
        "An open-source coding agent from the makers of the Qwen models. It works with other models, too.",
        ANY_AI,
    ),
    app(
        "aichat",
        "sigoden",
        "https://github.com/sigoden/aichat",
        "Chat with AI models from many providers in the terminal, ask about files, or have it write a command for you.",
        ANY_AI,
    ),
    app(
        "tgpt",
        "aandrew-me",
        "https://github.com/aandrew-me/tgpt",
        "Asks an AI a question from the terminal, without an account or a key for its free providers.",
        "Internet. What you ask goes to the provider, so leave out anything private.",
    ),
    app(
        "llmfit",
        "Alex Jones",
        "https://github.com/AlexsJones/llmfit",
        "Looks at the memory and processor of the device, and says which AI models can run on it and how well.",
        "",
    ),
    app(
        "llama-cpp",
        "The ggml project",
        "https://github.com/ggml-org/llama.cpp",
        "Runs AI language models on the device itself, without internet.",
        "A model file (GGUF), which you download yourself. Only small models fit this device, and they are slow.",
    ),
    app(
        "whisper-cpp",
        "The ggml project",
        "https://github.com/ggml-org/whisper.cpp",
        "Turns recorded speech into text on the device itself, without internet. Airborne uses the same engine.",
        "A model file, which you download yourself. The smallest ones are best for this device.",
    ),
    app(
        "ollama",
        "Ollama",
        "https://ollama.com/",
        "Downloads AI models and runs them on the device, without sending your questions anywhere. Other apps can use its \
         models, too.",
        "Room for the models. Only small ones fit this device, and they are slow.",
    ),
    // ---- Arch packages without a page on Flathub
    app(
        "syncthing",
        "The Syncthing Foundation",
        "https://syncthing.net/",
        "Keeps folders the same on several of your devices. The files go straight from one to the other, encrypted, and not \
         through anybody's cloud. You set it up on a page in the browser.",
        "Syncthing on the other device, too.",
    ),
    app(
        "mangohud",
        "The MangoHud project",
        "https://github.com/flightlessmango/MangoHud",
        "Shows frames per second, temperature, and how busy the device is, in a corner of a game.",
        "A game to show it in, for example from Steam.",
    ),
    app(
        "gparted",
        "The GParted project",
        "https://gparted.org/",
        "Creates, resizes, copies and formats partitions on drives, USB sticks and memory cards.\n\n\
         A mistake here can erase everything on a drive. Check that you have chosen the right one.",
        "",
    ),
    app(
        "kdeconnect",
        "KDE",
        "https://kdeconnect.kde.org/",
        "Connects your phone and the device: see the phone's notifications here, share files and what you copied, and use the \
         phone as a remote control.",
        "The KDE Connect app on the phone, and both on the same Wi-Fi.",
    ),
    app(
        "scrcpy",
        "Genymobile",
        "https://github.com/Genymobile/scrcpy",
        "Shows the screen of an Android phone on the device, and lets you control it from here. Nothing is installed on the \
         phone.",
        "An Android phone with USB debugging switched on, and a USB cable.",
    ),
    app(
        "gamescope",
        "Valve",
        "https://github.com/ValveSoftware/gamescope",
        "Runs a game in a small desktop of its own, as the Steam Deck does. It can draw the game smaller and make it larger \
         again, which helps slow games.",
        "A game to run in it. You add gamescope to the command that starts it.",
    ),
    app(
        "gamemode",
        "Feral Interactive",
        "https://github.com/FeralInteractive/gamemode",
        "Lets a game ask the device for its full speed while it runs, and puts everything back afterwards.",
        "A game that asks for it, or \"gamemoderun\" before the command that starts it.",
    ),
    app(
        "lazygit",
        "Jesse Duffield",
        "https://github.com/jesseduffield/lazygit",
        "Git with panels and single keys instead of long commands: see changes, commit, change branches and solve conflicts, \
         in the terminal.",
        "A project that uses Git.",
    ),
    app(
        "alacritty",
        "The Alacritty project",
        "https://alacritty.org/",
        "A fast terminal that draws with the graphics chip. It is kept simple, and is set up with a text file.",
        "",
    ),
    app(
        "kitty",
        "Kovid Goyal",
        "https://sw.kovidgoyal.net/kitty/",
        "A fast terminal with tabs, several terminals in one window, and pictures inside the terminal.",
        "",
    ),
    app(
        "ghostty",
        "The Ghostty project",
        "https://ghostty.org/",
        "A fast terminal with tabs, splits and many color themes, which works well without any setting up.",
        "",
    ),
    app(
        "tmux",
        "The tmux project",
        "https://github.com/tmux/tmux",
        "Several terminals in one, which keep running when you close the window. Come back later and carry on.",
        "",
    ),
    app(
        "zellij",
        "The Zellij project",
        "https://zellij.dev/",
        "Several terminals side by side in one window. Its keys are always shown at the bottom, so there is little to \
         remember.",
        "",
    ),
    app(
        "btop",
        "aristocratos",
        "https://github.com/aristocratos/btop",
        "Shows how busy the processor, memory, drives and network are, with graphs, and which programs cause it. Programs can \
         be stopped from here.",
        "",
    ),
    app(
        "htop",
        "The htop developers",
        "https://htop.dev/",
        "A list of all running programs with the memory and processor time they take. Programs can be stopped from here.",
        "",
    ),
    app(
        "fastfetch",
        "The Fastfetch project",
        "https://github.com/fastfetch-cli/fastfetch",
        "Shows what is in the device at a glance: system, processor, memory, screen and battery.",
        "",
    ),
    app(
        "veracrypt",
        "The VeraCrypt project",
        "https://veracrypt.io/",
        "Makes encrypted containers and drives that open only with your password.\n\n\
         Nobody can recover the files if you forget it.",
        "",
    ),
    app(
        "gnome-disks",
        "The GNOME Project",
        "https://apps.gnome.org/DiskUtility/",
        "Shows your drives and how healthy they are, formats USB sticks and memory cards, and writes system images to them.\n\n\
         Formatting erases what is on a drive. Check that you have chosen the right one.",
        "",
    ),
    app(
        "gsmartcontrol",
        "Alexander Shaduri",
        "https://gsmartcontrol.shaduri.dev/",
        "Reads what a drive reports about its own health and runs its built-in tests, to find a failing drive early.",
        "",
    ),
    app(
        "gufw",
        "The Gufw project",
        "https://github.com/costales/gufw",
        "A simple window for the firewall: switch it on, and choose which programs others on the network may reach.",
        "",
    ),
    app(
        "windows-programs",
        "The Wine project",
        "https://www.winehq.org/",
        "Wine runs programs made for Windows without Windows. Once it is installed, tap an .exe or .msi file to install \
         that program. It then has its own place in Start, and is uninstalled there like any other app.\n\n\
         • Many smaller and older programs work well. Some don't, and Microsoft 365, programs that need their own drivers \
         and games with cheat protection usually won't\n\
         • Each program is kept apart from the others, and sees none of your files but the folder Windows in Documents\n\
         • The first program takes a little longer, as Windows support is set up then",
        "About 1.3 GB of free space.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    #[test]
    fn every_app_flathub_does_not_know_has_a_text() {
        for item in store::own_apps() {
            assert!(about(item.text("id")).is_some(), "{} comes with AshlarOS", item.text("id"));
        }
        for app in &crate::web_apps::APPS {
            assert!(about(app.id).is_some(), "{} is one of Wilson's apps", app.id);
        }
        for id in crate::ai_apps::all() {
            assert!(about(id).is_some() || id == "artcraft-launcher", "{id} is installed by ashlar-ai");
        }
    }

    #[test]
    fn the_texts_are_complete() {
        for (at, app) in ABOUT.iter().enumerate() {
            assert!(!ABOUT[..at].iter().any(|other| other.id == app.id), "{} is there twice", app.id);
            assert!(app.website.starts_with("https://"), "{}", app.id);
            assert!(!app.developer.is_empty() && app.text.len() > 35, "{}", app.id);
            for text in [app.text, app.needs] {
                assert!(!text.contains("  "), "{} has a gap in its text", app.id);
                assert!(text.is_empty() || text.lines().all(|line| line == line.trim()), "{}", app.id);
            }
        }
    }
}
