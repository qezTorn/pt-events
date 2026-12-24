// PT Events progressive client helpers (zero build step, works offline & in TornPDA)

// Interactive Battleship Fleet Placement Helper (used on /events/:slug/ships)
window.shipPlacer = function (gridSize, fleetSpecs, existingShips) {
  return {
    gridSize,
    fleetSpecs, // [{ index, name, length }]
    selectedIdx: 0,
    orientation: "H",
    placements: [], // indexed by ship index: { row_idx, col_idx, orientation } | null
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

      // Check overlap with other ships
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

// Visual Torn-Log Rule Builder (used on /events/:slug/manage and /templates)
window.goalRuleBuilder = function () {
  return {
    combinator: "all",
    subgoals: [
      {
        label: "Goal 1",
        log_type_id: "",
        aggregation: "count",
        value_field: "",
        target: 1,
        per_member_target: 1,
        filters: [],
      },
    ],
    addSubgoal() {
      this.subgoals.push({
        label: `Goal ${this.subgoals.length + 1}`,
        log_type_id: "",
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
    toRuleJson() {
      const payload = {
        combinator: this.combinator,
        subgoals: this.subgoals.map((sg) => {
          const ids = String(sg.log_type_id || "")
            .split(",")
            .map((x) => parseInt(x.trim(), 10))
            .filter((n) => !Number.isNaN(n) && n > 0);
          return {
            label: sg.label || "Goal",
            log_type_ids: ids,
            aggregation: sg.aggregation || "count",
            value_field: sg.value_field && sg.value_field.trim() ? sg.value_field.trim() : null,
            target: parseFloat(sg.target) || 1,
            per_member_target: parseFloat(sg.per_member_target) || 1,
            filters: (sg.filters || [])
              .filter((f) => f.field && f.value !== "")
              .map((f) => ({ field: f.field.trim(), op: f.op, value: String(f.value).trim() })),
          };
        }),
      };
      return JSON.stringify(payload);
    },
  };
};
