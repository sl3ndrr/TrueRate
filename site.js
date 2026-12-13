document.documentElement.classList.add('js');

const menu = document.querySelector('#menu');
const bar = document.querySelector('.bar');
const links = [...document.querySelectorAll('#nav a')];
const sections = links.map(link => document.querySelector(link.hash));

function setMenu(open) {
  menu.setAttribute('aria-expanded', String(open));
  menu.setAttribute('aria-label', open ? 'Menü schließen' : 'Menü öffnen');
}

menu.addEventListener('click', () => {
  const opening = menu.getAttribute('aria-expanded') === 'false';
  setMenu(opening);
  if (opening) links[0].focus({preventScroll: true});
});
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) setMenu(false);
});
document.addEventListener('focusin', event => {
  if (!bar.contains(event.target)) setMenu(false);
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    setMenu(false);
    menu.focus();
  }
});

function trackSection() {
  const current = sections.findLast(s => s.getBoundingClientRect().top <= bar.offsetHeight + 64);
  links.forEach((link, index) => {
    if (sections[index] === current) link.setAttribute('aria-current', 'location');
    else link.removeAttribute('aria-current');
  });
}
window.addEventListener('scroll', trackSection, {passive: true});
window.addEventListener('resize', trackSection);
trackSection();

const cursor = document.querySelector('.cursor');
const frame = cursor.querySelector('input');
const play = document.querySelector('#play');
const letters = document.querySelectorAll('.frames.blue b');
let timer;

function selectFrame(index) {
  frame.value = index;
  const type = index % 2 === 0 ? 'neuer Inhalt' : 'Duplikat';
  const time = (index * 1000 / 60).toLocaleString('de-DE', {maximumFractionDigits: 1});
  const label = `Bild ${index + 1} von 6, ${time} ms, ${letters[index].textContent}, ${type}`;
  cursor.style.setProperty('--pos', index * 100 / 6 + '%');
  frame.setAttribute('aria-valuetext', label);
  frame.title = label;
}

function stop() {
  clearInterval(timer);
  timer = undefined;
  play.classList.remove('playing');
  play.title = 'Beispiel in Zeitlupe abspielen';
  play.setAttribute('aria-label', play.title);
}

play.addEventListener('click', () => {
  if (timer) return stop();
  if (frame.valueAsNumber === 5 || !frame.dataset.started) selectFrame(0);
  frame.dataset.started = 'true';
  play.classList.add('playing');
  play.title = 'Wiedergabe pausieren';
  play.setAttribute('aria-label', play.title);
  timer = setInterval(() => {
    const next = frame.valueAsNumber + 1;
    if (next === 6) return stop();
    selectFrame(next);
  }, 720);
});
frame.addEventListener('input', () => {
  stop();
  frame.dataset.started = 'true';
  selectFrame(frame.valueAsNumber);
});
// The slider covers six equal cells. Snap pointer input to the start of each cell.
function scrub(event) {
  const box = frame.getBoundingClientRect();
  const index = Math.floor((event.clientX - box.left) * 6 / box.width);
  stop();
  frame.dataset.started = 'true';
  selectFrame(Math.min(5, Math.max(0, index)));
}
frame.addEventListener('pointerdown', event => {
  event.preventDefault();
  frame.focus({preventScroll: true});
  frame.setPointerCapture(event.pointerId);
  scrub(event);
});
frame.addEventListener('pointermove', event => {
  if (frame.hasPointerCapture(event.pointerId)) scrub(event);
});
document.addEventListener('visibilitychange', stop);
cursor.hidden = play.hidden = false;
selectFrame(frame.valueAsNumber);

const copy = document.querySelector('#copy');
const command = document.querySelector('pre code');
if (navigator.clipboard) copy.hidden = false;
copy.addEventListener('click', async () => {
  const label = copy.querySelector('span');
  try {
    await navigator.clipboard.writeText(command.textContent);
    label.textContent = 'Kopiert';
  } catch {
    const selection = window.getSelection();
    selection.selectAllChildren(command);
    label.textContent = 'Zum Kopieren markiert';
  }
  setTimeout(() => { label.textContent = 'Kopieren'; }, 2500);
});
