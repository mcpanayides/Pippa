const $ = id => document.getElementById(id);
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const plural = (n, one, many = one + 's') => `${n} ${n === 1 ? one : many}`;
const show = (el, on) => { el.hidden = !on; return el; };
const make = (tag, cls, text) => Object.assign(document.createElement(tag), { className: cls, textContent: text ?? '' });
let now, checked = false;

const RESULT = { waiting: 'Waiting', installing: 'Installing…', installed: 'Updated', restart: 'Restart to finish', failed: 'Not updated' };

/** What Pippa says, and the face she says it with. */
function words(s, n) {
  if (s.renewing != null) return ['looking', 'Fetching a newer me', 'I will restart when it is ready.'];
  if (s.missing) return ['worried', 'I need a little help from Windows', "Windows' App Installer isn't on this PC, and I can't update anything without it."];
  if (s.busy === 'installing') {
    const at = s.rows.find(r => r.step === 'installing');
    const title = at ? `Updating ${at.name}` : 'Starting';
    if (s.closing) return ['looking', title, "I'll close when this one is finished. To close now, close me again."];
    if (s.stopping) return ['looking', title, "I'll stop when this one is finished."];
    return ['looking', title, `${n.over} of ${n.over + n.left} finished. If Windows asks for permission, that's for this app.`];
  }
  if (s.busy === 'checking' || !checked) return ['looking', 'Looking for updates', 'This usually takes less than a minute.'];
  if (n.over) {
    const bits = [];
    if (n.restart) bits.push(`${plural(n.restart, 'app')} will finish when you restart your PC.`);
    if (n.failed) bits.push(`${plural(n.failed, "app wasn't", "apps weren't")} updated. The reason is in the list.`);
    const good = n.installed + n.restart;
    return [n.failed ? 'worried' : 'happy', good ? `${n.failed ? '' : 'All done. '}${plural(good, 'app')} updated${n.failed ? '' : '.'}` : 'Nothing was updated', bits.join(' ') || 'Thank you for asking me.'];
  }
  if (s.problem && !s.rows.length) return ['worried', "I couldn't check for updates", 'Windows gave me the message below.'];
  if (!s.rows.length) return ['asleep', 'Everything is up to date', 'Nothing for me to do.'];
  return ['happy', s.rows.length === 1 ? 'One update is ready' : `${s.rows.length} updates are ready`, 'May I install the ones you ticked?'];
}

function line(r, s) {
  const li = make('li'), label = make('label'), box = make('input');
  li.dataset.step = r.step;
  box.type = 'checkbox';
  box.checked = r.picked;
  box.disabled = s.busy !== 'no' || !['ready', 'failed'].includes(r.step);
  box.onchange = () => invoke('pick', { ids: [r.id], on: box.checked });
  box.dataset.id = r.id;
  const name = make('span', 'name', r.name);
  name.title = `${r.name}\n${r.id}`;
  label.append(box, name);
  if (r.step === 'ready') {
    const v = make('span', 'versions', r.from.toLowerCase() === 'unknown' ? 'to ' : `${r.from} to `);
    v.append(make('b', '', r.to));
    label.append(v);
  } else label.append(make('span', 'result', RESULT[r.step]));
  const note = r.detail || (r.step === 'ready' && r.caution);
  if (note) label.append(make('span', 'note', note));
  li.append(label);
  return li;
}

function draw(s) {
  if (s.busy === 'checking') checked = true;
  now = s;
  const count = step => s.rows.filter(r => r.step === step).length;
  const n = { installed: count('installed'), restart: count('restart'), failed: count('failed') };
  n.over = n.installed + n.restart + n.failed;
  n.left = count('waiting') + count('installing');
  const [mood, title, sub] = words(s, n);
  $('pip').dataset.mood = mood;
  if ($('title').textContent !== title) $('title').textContent = title;
  $('sub').textContent = sub;

  const installing = s.busy === 'installing', checking = s.busy === 'checking' || !checked, idle = !installing && !checking && s.renewing == null;
  const bar = show($('bar'), installing || s.renewing != null);
  const part = s.renewing != null ? s.renewing / 100 : n.over / Math.max(1, n.over + n.left);
  bar.firstChild.style.transform = `scaleX(${part})`;
  bar.setAttribute('aria-valuenow', Math.round(part * 100));

  show($('newer'), s.newer && !installing);
  $('newer').firstElementChild.textContent = `Pippa ${s.newer} is out. You have ${s.version}.`;
  $('renew').textContent = s.portable ? 'Get it' : s.renewing != null ? `${s.renewing}%` : 'Update Pippa';
  $('renew').disabled = !idle;
  show($('problem'), s.problem).textContent = s.problem;

  // Rebuilding the list must not lose the person's place in it.
  const at = document.activeElement?.dataset?.id;
  $('list').replaceChildren(...(checking
    ? [62, 44, 71, 38, 55].map(w => { const li = make('li', 'ghost'), i = make('i'); i.style.width = w + '%'; li.append(i); return li; })
    : s.rows.map(r => line(r, s))));
  if (at) $('list').querySelector(`[data-id="${CSS.escape(at)}"]`)?.focus();
  if (installing) $('list').querySelector('[data-step=installing]')?.scrollIntoView({ block: 'nearest' });

  const open = s.rows.filter(r => ['ready', 'failed'].includes(r.step)), picked = open.filter(r => r.picked).length;
  show($('tools'), s.rows.length && !checking && !installing);
  $('all').checked = open.length > 0 && picked === open.length;
  $('all').indeterminate = picked > 0 && picked < open.length;
  $('all').disabled = !idle || !open.length;
  $('count').textContent = open.length ? `${picked} of ${open.length} ticked` : 'Nothing left to update';
  $('again').disabled = !idle;

  const none = !s.rows.length && idle;
  show($('empty'), none);
  $('empty').firstElementChild.textContent = s.missing
    ? 'App Installer is free and made by Microsoft. Install it from the Microsoft Store, then check again.'
    : 'Come back whenever you like. I only look when you open me, and I never install anything you did not tick.';
  $('empty').lastElementChild.textContent = s.missing ? 'Open the Microsoft Store' : 'Check again';

  $('foot').textContent = installing ? 'Leave the apps being updated closed until I finish.'
    : picked && idle ? 'Save your work first. Some apps close while they are updated.'
    : s.missing ? '' : 'Updates come from winget, the package manager built into Windows.';
  const go = show($('go'), installing || picked || s.missing);
  go.textContent = installing ? 'Stop after this one' : s.missing ? 'Check again'
    : n.failed && picked === n.failed && open.every(r => !r.picked || r.step === 'failed') ? 'Try again' : `Install ${plural(picked, 'update')}`;
  go.disabled = installing ? s.stopping : !idle;
  $('version').textContent = `Pippa ${s.version}`;
}

$('go').onclick = () => invoke(now.busy === 'installing' ? 'stop' : now.missing ? 'check' : 'install');
$('again').onclick = () => invoke('check');
$('empty').lastElementChild.onclick = () => now.missing ? invoke('open', { what: 'winget' }) : invoke('check');
$('renew').onclick = () => now.portable ? invoke('open', { what: 'release' }) : invoke('renew');
$('all').onchange = e => invoke('pick', { ids: now.rows.filter(r => ['ready', 'failed'].includes(r.step)).map(r => r.id), on: e.target.checked });
document.querySelectorAll('[data-open]').forEach(b => b.onclick = () => invoke('open', { what: b.dataset.open }));

listen('state', e => draw(e.payload)).then(() => invoke('state')).then(s => { checked = s.busy !== 'no' || s.rows.length > 0 || s.missing || !!s.problem; draw(s); });
