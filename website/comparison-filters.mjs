const filters = document.getElementById("comparison-filters");
const runs = document.getElementById("comparison-runs");
const writtenIn = document.getElementById("comparison-implementation");
const platform = document.getElementById("comparison-platform");
const tested = document.getElementById("comparison-tested");
const benchmarked = document.getElementById("comparison-benchmarked");
const platformNote = document.getElementById("comparison-platform-note");
const status = document.getElementById("comparison-filter-status");
const charts = document.getElementById("benchmark-charts");
const projects = new Map();
for (const row of document.querySelectorAll(".luau-comparison-wide tbody tr")) {
  const [, runtime, implementation] = Array.from(row.cells, cell => cell.textContent.trim());
  const name = row.dataset.comparisonProject;
  const languages = runtime.split(",").map(language => language.trim());
  const evidence = [...row.querySelectorAll("button.platform-link")].flatMap(badge => {
    const names = badge.dataset.comparisonPlatforms.split(",");
    const tested = badge.dataset.comparisonStatus === "✓";
    return names.map(platform => ({ platform, tested }));
  });
  projects.set(name, { row, languages, evidence, implementation: implementation === "Rust" ? "rust" : "native" });
}
for (const card of document.querySelectorAll(".luau-comparison-narrow > details")) {
  projects.get(card.dataset.comparisonProject).card = card;
}
const picks = new Set();
const pickerOptions = document.getElementById("comparison-project-options");
const picksCount = document.getElementById("comparison-picks-count");
const pickInputs = new Map();
for (const name of projects.keys()) {
  const label = document.createElement("label");
  const input = document.createElement("input");
  input.type = "checkbox";
  label.append(input, name);
  pickerOptions.append(label);
  pickInputs.set(input, name);
}
function isPicked(name) {
  return picks.size === 0 || picks.has(name);
}
function clearPicks() {
  picks.clear();
  for (const input of pickInputs.keys()) input.checked = false;
}
const chartRows = Array.from(charts.querySelectorAll(".benchmark-engine"), row => {
  const name = row.firstElementChild.textContent.trim();
  const engine = row.dataset.benchmarkEngine;
  if (engine.startsWith("mlua-")) {
    const language = engine === "mlua-lua54" ? "Lua" : "Luau";
    return { ...projects.get("mlua"), row, name, projectName: "mlua", languages: [language] };
  }
  return { ...projects.get(name), row, name, projectName: name };
});
const projectEmpty = document.createElement("p");
projectEmpty.className = "comparison-filter-empty";
projectEmpty.textContent = "No projects match these filters.";
const projectViews = document.querySelectorAll(".luau-comparison-wide, .luau-comparison-narrow");
projectViews[0].before(projectEmpty);

const measures = document.getElementById("benchmark-measures");
const options = document.querySelector(".benchmark-options");
const chartEmpty = document.createElement("p");
chartEmpty.className = "comparison-filter-empty";
chartEmpty.textContent = "No benchmark results match these filters.";
measures.before(chartEmpty);

function matches(item) {
  const languageMatches = runs.value === "other"
    ? !item.languages.some(language => language === "Luau" || language === "Lua")
    : !runs.value || item.languages.includes(runs.value);
  const platformMatches = !(platform.value || tested.checked) || item.evidence.some(check =>
    (!platform.value || check.platform === platform.value) && (!tested.checked || check.tested));
  return languageMatches && platformMatches && (!writtenIn.value || item.implementation === writtenIn.value);
}

function updateFilters() {
  const matchingRows = chartRows.filter(item => isPicked(item.projectName) && matches(item));
  const measuredRows = matchingRows.filter(item => !item.row.classList.contains("benchmark-skipped"));
  const measuredProjects = new Set(measuredRows.map(item => item.projectName));
  const measured = new Set(measuredRows.map(item => item.name));
  const matchingChartRows = new Set(matchingRows);

  let projectCount = 0;
  for (const [name, project] of projects) {
    const visible = isPicked(name) && matches(project) && (!benchmarked.checked || measuredProjects.has(name));
    project.row.hidden = project.card.hidden = !visible;
    projectCount += Number(visible);
  }
  projectEmpty.hidden = projectCount > 0;
  for (const view of projectViews) view.hidden = projectCount === 0;
  const showCharts = measured.size > 0;
  for (const item of chartRows) {
    item.row.hidden = !matchingChartRows.has(item) && item.name !== "Rustia";
  }
  charts.hidden = measures.hidden = options.hidden = !showCharts;
  chartEmpty.hidden = showCharts;
  platformNote.hidden = !(platform.value || tested.checked);
  const reference = showCharts && !measured.has("Rustia") ? " · Rustia shown as the 1× reference" : "";
  const projectLabel = projectCount === 1 ? "project" : "projects";
  const engineLabel = measured.size === 1 ? "configuration" : "configurations";
  picksCount.textContent = picks.size ? ` (${picks.size})` : "";
  status.textContent = `${projectCount} ${projectLabel} · ${measured.size} benchmark ${engineLabel}${reference}`;
}

filters.addEventListener("change", event => {
  const name = pickInputs.get(event.target);
  if (name) {
    if (event.target.checked) picks.add(name);
    else picks.delete(name);
  }
  updateFilters();
});
document.getElementById("comparison-clear-picks").addEventListener("click", () => {
  clearPicks();
  updateFilters();
});
document.getElementById("comparison-reset").addEventListener("click", () => {
  runs.value = writtenIn.value = platform.value = "";
  tested.checked = benchmarked.checked = false;
  clearPicks();
  updateFilters();
});
updateFilters();
status.hidden = filters.hidden = false;
