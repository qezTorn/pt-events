// PT Events progressive client helpers (zero build step, works offline & in TornPDA)

const PT_TRAVEL_COUNTRIES = [
  "Mexico", "Cayman Islands", "Canada", "Hawaii", "United Kingdom",
  "Argentina", "Switzerland", "Japan", "China", "UAE", "South Africa"
];

const PT_PLUSHIE_SET = [
  "Sheep Plushie", "Teddy Bear Plushie", "Kitten Plushie", "Jaguar Plushie",
  "Wolverine Plushie", "Nessie Plushie", "Red Fox Plushie", "Monkey Plushie",
  "Chamois Plushie", "Panda Plushie", "Lion Plushie", "Camel Plushie", "Stingray Plushie"
];

const PT_FLOWER_SET = [
  "Dahlia", "Orchid", "African Violet", "Cherry Blossom", "Peony",
  "Ceibo Flower", "Edelweiss", "Crocus", "Heather", "Tribulus Omanense", "Banana Orchid"
];

// Interactive Battleship Fleet Placement Helper (used on /events/:slug/ships)
window.shipPlacer = function (gridSize, fleetSpecs, existingShips) {
  return {
    gridSize,
    fleetSpecs, // [{ index, name, length }]
    selectedIdx: 0,
    orientation: "H",
    placements: [],
    errorMsg: "",

    init() {
      this.placements = this.fleetSpecs.map(() => null);
      if (Array.isArray(existingShips)) {
        for (const s of existingShips) {
          if (s.ship_index >= 0 && s.ship_index < this.placements.length) {
            this.placements[s.ship_index] = {
              row_idx: s.row_idx,
              col_idx: s.col_idx,
              orientation: s.orientation,
            };
          }
        }
      }
      this.selectFirstUnplaced();
    },

    selectFirstUnplaced() {
      const idx = this.placements.findIndex((p) => p === null);
      if (idx !== -1) this.selectedIdx = idx;
    },

    toggleOrientation() {
      this.orientation = this.orientation === "H" ? "V" : "H";
    },

    cellsFor(row, col, length, orient) {
      const out = [];
      for (let i = 0; i < length; i++) {
        out.push(orient === "H" ? [row, col + i] : [row + i, col]);
      }
      return out;
    },

    placeAt(row, col) {
      this.errorMsg = "";
      const spec = this.fleetSpecs[this.selectedIdx];
      if (!spec) return;
      const cells = this.cellsFor(row, col, spec.length, this.orientation);

      for (const [r, c] of cells) {
        if (r < 0 || c < 0 || r >= this.gridSize || c >= this.gridSize) {
          this.errorMsg = `${spec.name} (${spec.length}) doesn't fit there (${this.orientation}).`;
          return;
        }
      }

      for (let i = 0; i < this.placements.length; i++) {
        if (i === this.selectedIdx || !this.placements[i]) continue;
        const other = this.placements[i];
        const otherCells = this.cellsFor(other.row_idx, other.col_idx, this.fleetSpecs[i].length, other.orientation);
        for (const [r, c] of cells) {
          if (otherCells.some(([or, oc]) => or === r && oc === c)) {
            this.errorMsg = `Overlaps with ${this.fleetSpecs[i].name}.`;
            return;
          }
        }
      }

      this.placements[this.selectedIdx] = {
        row_idx: row,
        col_idx: col,
        orientation: this.orientation,
      };
      this.selectFirstUnplaced();
    },

    cellShipIndex(row, col) {
      for (let i = 0; i < this.placements.length; i++) {
        const p = this.placements[i];
        if (!p) continue;
        const cells = this.cellsFor(p.row_idx, p.col_idx, this.fleetSpecs[i].length, p.orientation);
        if (cells.some(([r, c]) => r === row && c === col)) return i;
      }
      return -1;
    },

    allPlaced() {
      return this.placements.every((p) => p !== null);
    },

    serializedPlacements() {
      return JSON.stringify(this.placements);
    },
  };
};

// Fresh-Pass Recipe-First Tile Wizard + Advanced Torn-Log Rule Editor
window.goalRuleBuilder = function (initialRuleJson, initialRecipe) {
  return {
    recipe: initialRecipe || "action_count",
    showAdvanced: false,
    countries: PT_TRAVEL_COUNTRIES,
    combinator: "all",
    subgoals: [
      {
        label: "Complete goal",
        log_type_id: "",
        log_type_hints: "",
        item_name_hint: "",
        aggregation: "count",
        value_field: "",
        target: 10,
        per_member_target: 1,
        filters: [],
      },
    ],

    // Guided recipe quick-state fields (synced cleanly into subgoals[0] when editing in Recipe mode)
    quickSendItem: "",
    quickSendQty: 1,
    quickSendReceiver: "",
    quickTravelCountry: "Cayman Islands",
    quickTravelFlights: 10,
    quickCashPreset: "money_mugged",
    quickCashTarget: 50000000,
    quickDropLogHint: "Item open",
    quickDropItem: "",
    quickDropMinQty: 1,
    quickStreakLogHint: "Casino high-low",
    quickStreakField: "streak",
    quickStreakTarget: 25,

    init() {
      if (initialRuleJson && initialRuleJson !== "{}") {
        try {
          const parsed = typeof initialRuleJson === "string" ? JSON.parse(initialRuleJson) : initialRuleJson;
          if (parsed && Array.isArray(parsed.subgoals) && parsed.subgoals.length > 0) {
            this.combinator = parsed.combinator || "all";
            this.subgoals = parsed.subgoals.map((sg) => ({
              label: sg.label || "Goal",
              log_type_id: Array.isArray(sg.log_type_ids) ? sg.log_type_ids.join(",") : "",
              log_type_hints: Array.isArray(sg.log_type_hints) ? sg.log_type_hints.join(", ") : "",
              item_name_hint: sg.item_name_hint || "",
              aggregation: sg.aggregation || "count",
              value_field: sg.value_field || "",
              target: sg.target ?? 1,
              per_member_target: sg.per_member_target ?? 1,
              filters: Array.isArray(sg.filters) ? sg.filters.map((f) => ({ ...f })) : [],
            }));
            this.showAdvanced = true;
          }
        } catch (_e) {
          // Fall back to clean default state
        }
      }
    },

    selectRecipe(kind) {
      this.recipe = kind;
      if (kind === "action_count") {
        this.combinator = "all";
        this.subgoals = [{
          label: "Complete action",
          log_type_id: "",
          log_type_hints: "",
          item_name_hint: "",
          aggregation: "count",
          value_field: "",
          target: 25,
          per_member_target: 1,
          filters: [],
        }];
      } else if (kind === "send_item") {
        this.applySendItemRecipe();
      } else if (kind === "container_pull") {
        this.applyDropRecipe();
      } else if (kind === "cumulative_value") {
        this.applyCashRecipe();
      } else if (kind === "travel_runs") {
        this.applyTravelRecipe();
      } else if (kind === "item_set") {
        this.loadPlushieSet();
      } else if (kind === "streak") {
        this.applyStreakRecipe();
      } else if (kind === "manual") {
        this.combinator = "all";
        this.subgoals = [{
          label: "Manual verification",
          log_type_id: "",
          log_type_hints: "",
          item_name_hint: "",
          aggregation: "count",
          value_field: "",
          target: 1,
          per_member_target: 1,
          filters: [],
        }];
        this.showAdvanced = false;
      }
    },

    applySendItemRecipe() {
      this.combinator = "all";
      const filters = [];
      if (String(this.quickSendReceiver || "").trim()) {
        filters.push({ field: "receiver", op: "eq", value: String(this.quickSendReceiver).trim() });
      }
      const itemVal = String(this.quickSendItem || "").trim();
      const isNumericItem = /^\d+$/.test(itemVal);
      if (isNumericItem) {
        filters.push({ field: "item", op: "eq", value: itemVal });
      }
      this.subgoals = [{
        label: `Send ${this.quickSendQty || 1}× ${itemVal || "Item"}`,
        log_type_id: "4102",
        log_type_hints: "Item send",
        item_name_hint: isNumericItem ? "" : itemVal,
        aggregation: "sum_field",
        value_field: "quantity",
        target: parseFloat(this.quickSendQty) || 1,
        per_member_target: 1,
        filters,
      }];
    },

    applyDropRecipe() {
      this.combinator = "all";
      const itemVal = String(this.quickDropItem || "").trim();
      const isNumericItem = /^\d+$/.test(itemVal);
      const filters = [];
      if (isNumericItem) {
        filters.push({ field: "item", op: "eq", value: itemVal });
      }
      const minQty = parseInt(this.quickDropMinQty, 10) || 1;
      if (minQty > 1) {
        filters.push({ field: "quantity", op: "gte", value: String(minQty) });
      }
      this.subgoals = [{
        label: minQty > 1 ? `Pull ${minQty}+ ${itemVal || "Item"} in 1 open` : `Pull ${itemVal || "Rare Item"}`,
        log_type_id: "",
        log_type_hints: this.quickDropLogHint || "Item open",
        item_name_hint: isNumericItem ? "" : itemVal,
        aggregation: "single_match",
        value_field: "",
        target: 1,
        per_member_target: 1,
        filters,
      }];
    },

    applyCashRecipe() {
      this.combinator = "all";
      const presetMap = {
        money_mugged: { label: "Total Cash Mugged", hint: "Attack mug" },
        reward: { label: "Bounty Value Claimed", hint: "Bounty claim" },
        credits: { label: "Mission Credits Earned", hint: "Mission complete" },
        money_won: { label: "Casino Winnings / Poker Score", hint: "Casino poker win" },
        quantity: { label: "Total Items Trashed", hint: "Item dump" },
        stat_gain: { label: "Total Battle Stats Gained", hint: "Gym train" },
      };
      const meta = presetMap[this.quickCashPreset] || { label: "Cumulative Total", hint: "" };
      this.subgoals = [{
        label: meta.label,
        log_type_id: "",
        log_type_hints: meta.hint,
        item_name_hint: "",
        aggregation: "sum_field",
        value_field: this.quickCashPreset || "money_mugged",
        target: parseFloat(this.quickCashTarget) || 1000000,
        per_member_target: 1,
        filters: [],
      }];
    },

    applyTravelRecipe() {
      this.combinator = "all";
      const country = this.quickTravelCountry || "Cayman Islands";
      this.subgoals = [{
        label: `Arrive in ${country}`,
        log_type_id: "",
        log_type_hints: "Travel arrive",
        item_name_hint: "",
        aggregation: "count",
        value_field: "",
        target: parseInt(this.quickTravelFlights, 10) || 10,
        per_member_target: 1,
        filters: [{ field: "destination", op: "contains", value: country }],
      }];
    },

    applyStreakRecipe() {
      this.combinator = "all";
      this.subgoals = [{
        label: `Reach ${this.quickStreakTarget || 5} in a row`,
        log_type_id: "",
        log_type_hints: this.quickStreakLogHint || "Casino high-low",
        item_name_hint: "",
        aggregation: "streak",
        value_field: this.quickStreakField || "",
        target: parseInt(this.quickStreakTarget, 10) || 5,
        per_member_target: 1,
        filters: [],
      }];
    },

    loadPlushieSet() {
      this.combinator = "all";
      this.subgoals = PT_PLUSHIE_SET.map((name) => ({
        label: name,
        log_type_id: "",
        log_type_hints: "Item buy abroad, Travel buy",
        item_name_hint: name,
        aggregation: "sum_field",
        value_field: "quantity",
        target: 1,
        per_member_target: 1,
        filters: [],
      }));
    },

    loadFlowerSet() {
      this.combinator = "all";
      this.subgoals = PT_FLOWER_SET.map((name) => ({
        label: name,
        log_type_id: "",
        log_type_hints: "Item buy abroad, Travel buy",
        item_name_hint: name,
        aggregation: "sum_field",
        value_field: "quantity",
        target: 1,
        per_member_target: 1,
        filters: [],
      }));
    },

    addSubgoal() {
      this.subgoals.push({
        label: `Goal ${this.subgoals.length + 1}`,
        log_type_id: "",
        log_type_hints: "",
        item_name_hint: "",
        aggregation: "count",
        value_field: "",
        target: 1,
        per_member_target: 1,
        filters: [],
      });
    },

    removeSubgoal(idx) {
      if (this.subgoals.length > 1) this.subgoals.splice(idx, 1);
    },

    addFilter(sgIdx) {
      this.subgoals[sgIdx].filters.push({ field: "item", op: "eq", value: "" });
    },

    removeFilter(sgIdx, fIdx) {
      this.subgoals[sgIdx].filters.splice(fIdx, 1);
    },

    previewSummary() {
      if (this.recipe === "manual") return "Manual screenshot/proof verification (Events Team review).";
      if (!this.subgoals.length) return "No sub-goals configured.";
      const joiner = this.combinator === "any" ? " OR " : " AND ";
      if (this.subgoals.length > 4) {
        return `${this.subgoals.length} sub-goals (${this.combinator.toUpperCase()}): ${this.subgoals[0].label}, ${this.subgoals[1].label}, …`;
      }
      return this.subgoals
        .map((sg) => `${sg.label || "Goal"} (${sg.aggregation}: ${sg.target})`)
        .join(joiner);
    },

    toRuleJson() {
      const payload = {
        combinator: this.combinator,
        subgoals: this.subgoals.map((sg) => {
          const ids = String(sg.log_type_id || "")
            .split(",")
            .map((x) => parseInt(x.trim(), 10))
            .filter((n) => !Number.isNaN(n) && n > 0);
          const hints = String(sg.log_type_hints || "")
            .split(",")
            .map((x) => x.trim())
            .filter(Boolean);
          const itemHint = String(sg.item_name_hint || "").trim();
          return {
            label: sg.label || "Goal",
            log_type_ids: ids,
            log_type_hints: hints,
            item_name_hint: itemHint || null,
            aggregation: sg.aggregation || "count",
            value_field: sg.value_field && sg.value_field.trim() ? sg.value_field.trim() : null,
            target: parseFloat(sg.target) || 1,
            per_member_target: parseFloat(sg.per_member_target) || 1,
            filters: (sg.filters || [])
              .filter((f) => f.field && String(f.value) !== "")
              .map((f) => ({ field: f.field.trim(), op: f.op, value: String(f.value).trim() })),
          };
        }),
      };
      return JSON.stringify(payload);
    },
  };
};

// Multi-select Library -> Event Board Composer with Live Weight & Ammo Calculator
window.boardComposer = function (currentWeight, items) {
  return {
    currentWeight: currentWeight || 0,
    items: items || [], // [{ id, title, category, difficulty, weight, ammo, scaling }]
    search: "",
    category: "",
    selectedIds: [],

    filtered() {
      const q = this.search.trim().toLowerCase();
      return this.items.filter((it) => {
        if (this.category && it.category !== this.category) return false;
        if (q && !it.title.toLowerCase().includes(q) && !it.category.toLowerCase().includes(q)) return false;
        return true;
      });
    },

    toggle(id) {
      const idx = this.selectedIds.indexOf(id);
      if (idx === -1) this.selectedIds.push(id);
      else this.selectedIds.splice(idx, 1);
    },

    isSelected(id) {
      return this.selectedIds.includes(id);
    },

    selectedWeight() {
      return this.items
        .filter((it) => this.selectedIds.includes(it.id))
        .reduce((acc, it) => acc + (it.weight || 0), 0);
    },

    selectedAmmo() {
      return this.items
        .filter((it) => this.selectedIds.includes(it.id))
        .reduce((acc, it) => acc + (it.ammo || 0), 0);
    },

    projectedWeight() {
      return this.currentWeight + this.selectedWeight();
    },

    selectAllVisible() {
      for (const it of this.filtered()) {
        if (!this.selectedIds.includes(it.id)) this.selectedIds.push(it.id);
      }
    },

    clearSelection() {
      this.selectedIds = [];
    },
  };
};
