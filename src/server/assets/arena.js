const themeKey = 'ai-arena-theme';

function applyTheme(value) {
    const theme = value === 'light' || value === 'system' ? value : 'dark';
    document.documentElement.dataset.theme = theme;
    const control = document.getElementById('theme');
    if (control) control.value = theme;
}

function restoreTheme() {
    try {
        applyTheme(localStorage.getItem(themeKey));
    } catch {
        applyTheme(document.documentElement.dataset.theme);
    }
}

restoreTheme();
window.addEventListener('pageshow', restoreTheme);
window.addEventListener('storage', event => {
    if (event.key === themeKey || event.key === null) restoreTheme();
});
document.addEventListener('DOMContentLoaded', () => {
    const menu = document.querySelector('.section-menu');
    document.addEventListener('click', event => {
        if (menu.open && !menu.contains(event.target)) menu.open = false;
    });
    menu.addEventListener('focusout', event => {
        if (event.relatedTarget && !menu.contains(event.relatedTarget)) menu.open = false;
    });
    menu.addEventListener('keydown', event => {
        if (event.key === 'Escape' && menu.open) {
            menu.open = false;
            menu.querySelector('summary').focus();
        }
    });
    const control = document.getElementById('theme');
    control.value = document.documentElement.dataset.theme;
    control.addEventListener('change', () => {
        applyTheme(control.value);
        try {
            localStorage.setItem(themeKey, control.value);
        } catch {
            // The selection still applies to this page when storage is unavailable.
        }
    });
});

document.addEventListener('DOMContentLoaded', () => {
    const control = document.getElementById('arena-mode');
    const error = document.getElementById('mode-error');
    let revision = 0;

    function show(mode) {
        document.documentElement.dataset.mode = mode;
        control.checked = mode === 'real';
    }

    async function refresh() {
        if (control.disabled || document.hidden) return;
        const request = ++revision;
        try {
            const response = await fetch('/api/mode', {cache: 'no-store'});
            if (response.ok) {
                const {mode} = await response.json();
                if (request === revision) show(mode);
            }
        } catch { /* Keep the server-rendered mode while disconnected. */ }
    }

    control.addEventListener('change', async () => {
        ++revision;
        control.disabled = true;
        error.hidden = true;
        try {
            const response = await fetch('/api/mode', {method: 'POST', body: new URLSearchParams({mode: control.checked ? 'real' : 'test'})});
            if (!response.ok) throw new Error();
            show((await response.json()).mode);
        } catch {
            show(document.documentElement.dataset.mode);
            error.hidden = false;
        } finally {
            control.disabled = false;
            refresh();
        }
    });
    window.addEventListener('pageshow', refresh);
    document.addEventListener('visibilitychange', refresh);
    setInterval(refresh, 3000);
});

function firstProviderSecret(select, provider) {
    const prefix = provider.toLowerCase();
    return Array.from(select.options).find(option =>
        !option.hasAttribute('data-configured-only') &&
        option.value.toLowerCase().replace(/^secrets\./, '').replace(/^"/, '').startsWith(prefix)
    )?.value ?? '';
}

function updateAgent(card, providerChanged, preset) {
    const provider = card.querySelector('[data-provider]');
    if (preset) provider.value = preset.agent;
    const option = provider.selectedOptions[0];
    const model = card.querySelector('[data-agent-model]');
    const custom = card.querySelector('[data-model-input]');
    const secret = card.querySelector('[data-field="profile"] select');
    const local = option.value === 'Ollama';
    if (providerChanged || preset) {
        const ids = option.dataset.models.split(' ').filter(Boolean);
        model.replaceChildren(...ids.map(id => new Option(id, id)), new Option('Custom model…', ''));
        custom.value = '';
        card.querySelector('[data-field="host"] input').value = preset?.inference_host || '';
        secret.value = local ? '' : firstProviderSecret(secret, option.value);
    }
    if (preset) {
        if (!Array.from(model.options).some(opt => opt.value === preset.model)) {
            model.insertBefore(new Option(preset.model, preset.model), model.lastElementChild);
        }
        model.value = preset.model;
        const profile = preset.secret_profile || '';
        if (profile && !Array.from(secret.options).some(entry => entry.value === profile)) {
            const entry = new Option(profile, profile);
            entry.dataset.configuredOnly = '';
            secret.add(entry);
        }
        secret.value = profile;
        card.querySelector('[data-field="temperature"] input').value = preset.temp;
        card.querySelector('[data-field="endpoint"] input').value = preset.api_endpoint || 'http://localhost:11434';
        card.querySelector('[name$="_prompt_file"]').value = preset.prompt_file || '';
        card.querySelector('[name$="_max_output_tokens"]').value = preset.max_output_tokens ?? '';
    }
    custom.disabled = Boolean(model.value);
    custom.closest('label').hidden = custom.disabled;
    if (custom.disabled) model.name = custom.name;
    else model.removeAttribute('name');

    // A family entry includes its YYYY-MM-DD snapshots.
    const family = (model.value || custom.value).trim().replace(/-\d{4}-\d{2}-\d{2}$/, '');
    const supported = option.dataset.temperature.split(' ').filter(Boolean);
    const reasoning = card.querySelector('[data-field="reasoning"] select');
    let reasoningModel = local ? family.split(':')[0] : family;
    if (option.value === 'Anthropic') reasoningModel = reasoningModel.replace(/-\d{8}$/, '');
    const capabilities = JSON.parse(option.dataset.reasoningModels);
    const levels = capabilities.find(([id]) => id === reasoningModel)?.[1] || '';
    const selected = preset ? preset.reasoning : reasoning.value;
    if (reasoning.dataset.levels !== levels) {
        const options = levels.split(' ').filter(Boolean).map(level => {
            const label = level === 'xhigh' ? 'Extra high' : level[0].toUpperCase() + level.slice(1);
            return new Option(label, level);
        });
        reasoning.replaceChildren(new Option('Provider default', ''), ...options);
        reasoning.dataset.levels = levels;
    }
    reasoning.value = selected && levels.split(' ').includes(selected) ? selected : '';
    const fields = {
        reasoning: Boolean(levels),
        temperature: (supported.includes('*') || supported.includes(family)) &&
            (option.value !== 'OpenAI' || !reasoning.value || reasoning.value === 'off'),
        endpoint: local,
        host: option.value === 'OpenRouter',
        profile: !local,
    };
    for (const [name, enabled] of Object.entries(fields)) {
        const field = card.querySelector(`[data-field="${name}"]`);
        field.hidden = !enabled;
        field.querySelector('input, select').disabled = !enabled;
    }
}

document.addEventListener('input', event => {
    if (event.target.matches('[data-model-input]')) {
        updateAgent(event.target.closest('[data-agent]'), false);
    }
});
document.addEventListener('change', event => {
    const card = event.target.closest('[data-agent]');
    if (card) {
        const saved = card.querySelector('[data-saved-agent]');
        if (event.target === saved) {
            if (saved.value) updateAgent(card, true, JSON.parse(saved.selectedOptions[0].dataset.config));
        } else {
            if (saved) saved.value = '';
            updateAgent(card, event.target.matches('[data-provider]'));
        }
    }
    const form = event.target.closest('form[action="/games/start"]');
    if (form && form.checkValidity()) {
        htmx.ajax('POST', '/games/defaults', {source: form, swap: 'none'});
    }
});
document.addEventListener('htmx:beforeSwap', event => {
    if (event.detail.xhr.status === 400 && ['start-form', 'matrix-form', 'matrix-feedback'].includes(event.detail.target.id)) {
        event.detail.shouldSwap = true;
        event.detail.isError = false;
    }
});

// Keep disclosures attached to the model when fresh scores reorder the table.
const expandedModels = new Set();

function showOpponents(button, expanded) {
    button.setAttribute('aria-expanded', String(expanded));
    document.getElementById(button.getAttribute('aria-controls')).hidden = !expanded;
}

document.addEventListener('click', event => {
    const button = event.target.closest('.model-toggle');
    if (!button) return;
    const expand = button.getAttribute('aria-expanded') === 'false';
    if (expand) expandedModels.add(button.id);
    else expandedModels.delete(button.id);
    showOpponents(button, expand);
});
document.addEventListener('htmx:afterSwap', event => {
    for (const button of event.detail.target.querySelectorAll('.model-toggle')) {
        if (expandedModels.has(button.id)) showOpponents(button, true);
    }
});

function selectedTaskCount(form) {
    const tasks = form.querySelectorAll('[data-bench-task]');
    const checked = form.querySelectorAll('[data-bench-task]:checked');
    const all = form.querySelector('[data-bench-all]');
    if (form.querySelector('[data-speedbench-selection]')) {
        if (all?.checked) return tasks.length;
        const indices = new Set(Array.from(checked, task => task.value));
        for (const group of form.querySelectorAll('[data-bench-group]:checked')) {
            for (const index of group.dataset.benchGroup.split(' ')) indices.add(index);
        }
        return indices.size;
    }
    all.checked = tasks.length > 0 && checked.length === tasks.length;
    all.indeterminate = checked.length > 0 && checked.length < tasks.length;
    for (const box of form.querySelectorAll('[data-bench-origin]')) {
        const members = form.querySelectorAll(`[data-bench-task][data-origin="${box.dataset.benchOrigin}"]`);
        const on = Array.from(members).filter(task => task.checked).length;
        box.checked = members.length > 0 && on === members.length;
        box.indeterminate = on > 0 && on < members.length;
    }
    return checked.length;
}

function updateMatrix(form) {
    const cards = Array.from(form.querySelectorAll('[data-agent]'));
    const taskCount = form.querySelector('[data-bench-count]');
    cards.forEach((card, index) => {
        card.querySelectorAll('[data-seat]').forEach(label => { label.textContent = index + 1; });
        card.querySelector('[data-remove-agent]').disabled = cards.length <= (taskCount ? 1 : 2);
    });
    if (taskCount) {
        const tasks = selectedTaskCount(form);
        const rounds = form.elements.rounds;
        const total = cards.length * tasks * (rounds ? rounds.valueAsNumber : 1);
        const maxAgents = Number(form.dataset.maxAgents || Infinity);
        form.querySelector('[data-add-agent]').disabled = cards.length >= maxAgents;
        const limit = Number(taskCount.dataset.limit);
        const roundLabel = rounds ? ` × ${rounds.value} ${rounds.valueAsNumber === 1 ? 'round' : 'rounds'}` : '';
        taskCount.textContent = `${cards.length} ${cards.length === 1 ? 'agent' : 'agents'} × ${tasks} ${tasks === 1 ? 'task' : 'tasks'}${roundLabel} · ${Number.isFinite(total) ? total : '—'} ${total === 1 ? 'run' : 'runs'}${total > limit ? ' (limit ' + limit + ')' : ''}`;
        form.querySelector('button[type=submit]').disabled = !(total > 0 && total <= limit);
        return;
    }
    const bracket = Boolean(form.elements.best_of);
    const repetitions = form.elements.best_of || form.elements.repetitions;
    const pairs = bracket ? cards.length - 1 : cards.length * (cards.length - 1) / 2;
    const total = pairs * repetitions.valueAsNumber;
    const output = form.querySelector('[data-match-count]');
    const limit = Number(output.dataset.limit);
    const tooMany = total > limit;
    repetitions.setCustomValidity(tooMany ? `Choose at most ${limit} total matches.` : '');
    if (bracket) {
        output.textContent = repetitions.validity.stepMismatch || !Number.isInteger(total) || total <= 0
            ? 'Enter a positive odd number of games.'
            : `${pairs} ${pairs === 1 ? 'pairing' : 'pairings'} · up to ${total} ${total === 1 ? 'game' : 'games'}${tooMany ? ` (limit ${limit})` : ''}`;
        return;
    }
    output.textContent = Number.isInteger(total) && total > 0
        ? `${pairs} ${pairs === 1 ? 'pair' : 'pairs'} · ${total} ${total === 1 ? 'match' : 'matches'} total${tooMany ? ` (limit ${limit})` : ''}`
        : 'Enter the number of matches per pair.';
}

document.addEventListener('click', event => {
    const button = event.target.closest('[data-add-agent], [data-remove-agent]');
    if (!button) return;
    const form = button.form;
    if (button.hasAttribute('data-add-agent')) {
        const slot = Number(form.dataset.nextSlot || 3);
        form.dataset.nextSlot = slot + 1;
        const card = form.querySelector('template').content.firstElementChild.cloneNode(true);
        for (const input of card.querySelectorAll('[name], [list], [id]')) {
            for (const attr of ['name', 'list', 'id']) {
                if (input.hasAttribute(attr)) {
                    input.setAttribute(attr, input.getAttribute(attr).replace('newslot', 'slot' + slot));
                }
            }
        }
        form.querySelector('#agent-list').append(card);
        card.querySelector('[data-provider]').focus();
    } else {
        (button.closest('[data-roster-entry]') || button.closest('[data-agent]')).remove();
        form.querySelector('[data-add-agent]').focus();
    }
    updateMatrix(form);
});
document.addEventListener('input', event => {
    if (event.target.closest('[data-speedbench-selection]')) {
        if (event.target.checked && event.target.matches('[data-bench-all]')) {
            for (const item of event.target.form.querySelectorAll('[data-bench-task], [data-bench-group]')) item.checked = false;
        } else if (event.target.checked) {
            event.target.form.elements.all_tasks.checked = false;
        }
    } else if (event.target.matches('[data-bench-all]')) {
        for (const task of event.target.form.querySelectorAll('[data-bench-task]')) {
            task.checked = event.target.checked;
        }
    } else if (event.target.matches('[data-bench-origin]')) {
        for (const task of event.target.form.querySelectorAll(`[data-bench-task][data-origin="${event.target.dataset.benchOrigin}"]`)) {
            task.checked = event.target.checked;
        }
    }
    if (event.target.matches('[data-bench-all], [data-bench-origin], [data-bench-group], [data-bench-task], [data-bench-rounds]') || (['repetitions', 'best_of'].includes(event.target.name) && event.target.form?.querySelector('[data-match-count]'))) {
        updateMatrix(event.target.form);
    }
});

function updateBenchForm(form) {
    const mock = form.elements.dry_run.checked;
    const models = form.elements.models.value.split(/[\s,]+/).filter(Boolean);
    const ollama = models.length > 0 && models.every(model => /^ollama:/i.test(model));
    form.elements.models.disabled = mock;
    form.querySelector('[data-key-profiles]').disabled = mock;
    form.querySelector('.bench-models').disabled = mock;
    form.querySelector('[data-add-model]').setCustomValidity(
        !mock && models.length === 0 ? 'Add at least one model or select Offline mock.' : ''
    );
    form.elements.server.disabled = mock || !ollama;
    form.querySelector('[data-ollama-endpoint]').hidden = form.elements.server.disabled;
}

function initBenchModels(form) {
    const picker = form.querySelector('[data-model-picker]');
    const select = picker.querySelector('[data-add-model]');
    const presets = select.querySelector('optgroup');
    const chips = picker.querySelector('.model-chips');
    const custom = picker.querySelector('.custom-model');
    const provider = picker.querySelector('[data-bench-provider]');
    let configured = Array.from(presets.children, option => option.value);
    const modelId = custom.querySelector('[data-custom-id]');
    const feedback = custom.querySelector('[data-model-feedback]');
    const input = form.elements.models;
    const selected = () => new Set(input.value.split(/[\s,]+/).filter(Boolean));
    const runKey = form.elements.run_key;
    const providerKeys = Array.from(form.querySelectorAll('[data-key-profiles] select[name^="key_"]'));
    const modelProviders = models => new Set(Array.from(models, model => model.split(':', 1)[0].toLowerCase()));
    const initialProviders = modelProviders(selected());
    // A validation response restores submitted choices, including "Use run default".
    const manualKeys = new Set(providerKeys.filter(key => key.value || initialProviders.has(key.name.slice(4))));

    function showProvider() {
        const prefix = provider.value + ':';
        presets.replaceChildren(...configured.filter(id => id.startsWith(prefix))
            .map(id => new Option(id.slice(prefix.length), id)));
        select.value = '';
        custom.hidden = true;
        modelId.value = '';
        render();
    }
    provider.addEventListener('change', showProvider);

    function updateKeys(models) {
        const providers = modelProviders(models);
        for (const key of providerKeys) {
            if (manualKeys.has(key)) continue;
            const provider = key.name.slice(4);
            key.value = !runKey.value && providers.has(provider) ? firstProviderSecret(key, provider) : '';
        }
    }

    form.addEventListener('change', event => {
        if (providerKeys.includes(event.target)) manualKeys.add(event.target);
        if (event.target === runKey) updateKeys(selected());
    });

    function render() {
        const models = selected();
        chips.replaceChildren();
        for (const model of models) {
            const item = document.createElement('li');
            const remove = document.createElement('button');
            remove.type = 'button';
            remove.textContent = '×';
            remove.setAttribute('aria-label', 'Remove ' + model);
            remove.addEventListener('click', () => {
                const remaining = selected();
                remaining.delete(model);
                input.value = [...remaining].join('\n');
                render();
                select.focus();
            });
            item.append(model, remove);
            chips.append(item);
        }
        for (const option of select.querySelectorAll('optgroup option')) option.disabled = models.has(option.value);
        updateKeys(models);
        updateBenchForm(form);
    }

    function add(model) {
        input.value = [...selected().add(model)].join('\n');
        select.value = '';
        custom.hidden = true;
        modelId.value = '';
        render();
        select.focus();
    }

    select.addEventListener('change', () => {
        custom.hidden = select.value !== 'custom';
        feedback.textContent = '';
        if (!custom.hidden) modelId.focus();
        else if (select.value) add(select.value);
    });
    async function addCustom(save) {
        const id = modelId.value.trim();
        if (!id || /[\s,]/.test(id)) {
            feedback.textContent = 'Enter a model ID without spaces or commas.';
            modelId.focus();
            return;
        }
        const model = provider.value + ':' + id;
        if (save) {
            feedback.textContent = 'Saving…';
            custom.disabled = true;
            provider.disabled = true;
            const launch = form.querySelector('button[type=submit]');
            launch.disabled = true;
            try {
                const response = await fetch('/toolbench/models', {
                    method: 'POST',
                    body: new URLSearchParams({provider: provider.value, model: id}),
                });
                const data = await response.json();
                if (!response.ok) throw new Error(data.error || 'Could not save model.');
                configured = data;
                showProvider();
            } catch (error) {
                feedback.textContent = error.message;
                return;
            } finally {
                custom.disabled = false;
                provider.disabled = false;
                launch.disabled = false;
            }
        }
        add(model);
    }
    custom.querySelector('[data-add-custom]').addEventListener('click', () => addCustom(false));
    custom.querySelector('[data-save-model]').addEventListener('click', () => addCustom(true));
    modelId.addEventListener('keydown', event => {
        if (event.key === 'Enter') {
            event.preventDefault();
            addCustom(false);
        }
    });
    input.addEventListener('input', render);
    picker.hidden = false;
    form.querySelector('[data-model-editor]').open = false;
    showProvider();
}

function formatBenchTimes(root) {
    for (const element of root.querySelectorAll('time[data-bench-time]')) {
        const date = new Date(Number(element.dataset.benchTime) * 1000);
        element.dateTime = date.toISOString();
        element.textContent = date.toLocaleString();
    }
}

document.addEventListener('DOMContentLoaded', () => {
    const form = document.querySelector('.bench-form');
    if (form?.querySelector('[data-bench-count]')) updateMatrix(form);
    if (form?.querySelector('[data-model-picker]')) {
        initBenchModels(form);
        form.addEventListener('input', () => updateBenchForm(form));
    }
    formatBenchTimes(document);
});
document.addEventListener('htmx:afterSwap', event => formatBenchTimes(event.detail.target));
