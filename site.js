// The devices AshlarOS has, or will have, a version for. To add one: a new entry here, and an ISO in the release whose
// name contains its `file` word. The Surface Go 2 is the one without such a word.
const DEVICES = [
  {
    name: "Surface Go 2", title: "Microsoft Surface Go 2", state: "In daily use.",
    text: "This is the tablet AshlarOS is made on and tested on, with the Pentium Gold processor. It is built to run on the Core m3 model, too.",
    points: ["Touch, the Type Cover and its touchpad", "Face unlock with the infrared camera", "Automatic brightness and rotation", "Speakers tuned for this tablet", "The keys for volume, brightness and music", "Xbox and PlayStation controllers"],
  },
  {
    name: "HP EliteBook x360 1030 G2", title: "HP EliteBook x360 1030 G2", state: "Built, but not tried on the laptop yet.",
    text: "This is the same system, with the same apps and updates. It has only run in a virtual machine so far, so there is no download yet. What is planned to work on the first day, and what is not:",
    points: ["Things drawn at the right size for its 13-inch screen", "Touch screen, touchpad and pen", "Turning the picture when it is folded into a tablet", "The smart card reader, for a CAC in Brave", "An encrypted drive that its security chip opens", "Not yet: unlocking with its fingerprint reader or its infrared camera"],
    file: "elitebook",
  },
  {
    name: "Dell XPS 15 9560", title: "Dell XPS 15 9560", state: "Planned, nothing is built yet.",
    text: "It comes after the EliteBook. It is a bigger laptop with two graphics chips, one from Intel and one from NVIDIA, so these have to be worked out first:",
    points: ["Everyday work on the Intel graphics, to save the battery", "The NVIDIA graphics for games", "Things drawn at the right size for its 15-inch screen", "Touchpad, sound, Wi-Fi and sleep"],
    file: "xps15",
  },
];

const bar = document.querySelector(".choose"), panel = document.getElementById("device");
const element = (tag, text) => Object.assign(document.createElement(tag), { textContent: text });

function show(at) {
  const device = DEVICES[at];
  [...bar.children].forEach((button, i) => {
    button.setAttribute("aria-selected", i === at);
    button.tabIndex = i === at ? 0 : -1;
  });
  const words = element("p", " " + device.text), list = document.createElement("ul");
  words.prepend(element("strong", device.state));
  list.append(...device.points.map(point => element("li", point)));
  panel.replaceChildren(element("h3", device.title), words, list);
  panel.setAttribute("aria-labelledby", "device-" + at);
}

DEVICES.forEach((device, at) => {
  const button = element("button", device.name);
  Object.assign(button, { type: "button", id: "device-" + at, onclick: () => show(at) });
  button.setAttribute("role", "tab");
  button.setAttribute("aria-controls", "device");
  button.onkeydown = event => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    const next = (at + step + DEVICES.length) % DEVICES.length;
    show(next);
    bar.children[next].focus();
  };
  bar.append(button);
});
show(0);

// The download button appears by itself as soon as a release on GitHub has an ISO.
fetch("https://api.github.com/repos/wilsonsamiano/ashlar-os/releases?per_page=10")
  .then(answer => (answer.ok ? answer.json() : []))
  .then(releases => {
    const others = DEVICES.map(device => device.file).filter(Boolean);
    for (const release of releases) {
      const iso = release.assets.find(file => file.name.endsWith(".iso") && !others.some(word => file.name.includes(word)));
      if (!iso) continue;
      const link = element("a", "Download " + release.tag_name);
      link.className = "button";
      link.href = iso.browser_download_url;
      link.style.cssText = "background:#0063b1;color:#fff";
      const size = element("p", (iso.size / 1e9).toFixed(1) + " GB. ");
      const notes = element("a", "What is in it");
      notes.href = release.html_url;
      size.append(notes);
      document.getElementById("download").replaceWith(link, size);
      return;
    }
  })
  .catch(() => {});
