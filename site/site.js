// Content remains available as a sequence of examples without JavaScript.
const menu = document.querySelector('.menu');
const nav = document.getElementById('navigation');
menu.hidden = false;
function setMenu(open) {
  menu.setAttribute('aria-expanded', String(open));
}
menu.addEventListener('click', () => setMenu(menu.getAttribute('aria-expanded') !== 'true'));
nav.addEventListener('click', () => setMenu(false));
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    setMenu(false);
    menu.focus();
  }
});

function addCopyButton(container, getCode) {
  const button = document.createElement('button');
  button.className = 'copy';
  button.type = 'button';
  button.innerHTML = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
    <rect x="8" y="8" width="12" height="13" rx="2"/>
    <path d="M15 5V4a1 1 0 0 0-1-1H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h1"/>
  </svg><span aria-live="polite">Copy</span>`;
  const label = button.querySelector('span');
  let timeout;
  function reset() {
    clearTimeout(timeout);
    label.textContent = 'Copy';
    button.classList.remove('ok');
  }
  button.addEventListener('click', async () => {
    reset();
    const code = getCode();
    try {
      // Copy the commands only, not their sample output.
      const commands = code.cloneNode(true);
      commands.querySelectorAll('samp, .prompt').forEach(output => output.remove());
      await navigator.clipboard.writeText(commands.textContent);
      button.classList.add('ok');
      label.textContent = 'Copied';
    } catch {
      const range = document.createRange();
      range.selectNodeContents(code);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      label.textContent = 'Selected';
    }
    timeout = setTimeout(reset, 2500);
  });
  container.append(button);
  return reset;
}

document.querySelectorAll('[data-switch]').forEach(group => {
  const buttons = [...group.querySelectorAll('.choices button')];
  const panels = buttons.map(button => document.getElementById(button.getAttribute('aria-controls')));
  const bar = group.querySelector('.bar');
  const resetCopy = bar && addCopyButton(bar, () => group.querySelector('[data-panel]:not([hidden]) code'));

  function activate(index) {
    buttons.forEach((button, i) => {
      button.setAttribute('aria-pressed', String(i === index));
      panels[i].hidden = i !== index;
    });
    if (resetCopy) resetCopy();
  }
  buttons.forEach((button, i) => {
    button.addEventListener('click', () => activate(i));
    button.addEventListener('keydown', event => {
      const count = buttons.length;
      const index = {
        ArrowRight: (i + 1) % count,
        ArrowLeft: (i + count - 1) % count,
        Home: 0,
        End: count - 1
      }[event.key];
      if (index === undefined) return;
      event.preventDefault();
      buttons[index].focus();
      activate(index);
    });
  });
  group.dataset.ready = '';
  activate(0);
});

document.querySelectorAll('.block:not(.no-copy)').forEach(block => {
  addCopyButton(block, () => block.querySelector('code'));
});

// A long "On this page" starts closed on phones, so the page's text comes first.
if (matchMedia('(max-width: 960px)').matches) {
  document.querySelectorAll('.toc details').forEach(details => {
    if (details.querySelectorAll('a').length > 8) details.open = false;
  });
}
