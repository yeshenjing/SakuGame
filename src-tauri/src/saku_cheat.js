/*:
 * @target MZ MV
 * @plugindesc SakuGame 游戏内实时修改器（悬浮常驻、可拖动折叠、左 Ctrl 加速）v1.0
 * @author SakuGame
 * @param ctrlSpeedup
 * @text 启用左 Ctrl 加速
 * @default true
 * @param speedRate
 * @text 默认加速倍率
 * @default 3
 * @param startCollapsed
 * @text 启动时默认化小
 * @default false
 */

(function () {
  "use strict";
  if (window.__SAKU_CHEAT_LOADED__) return;
  window.__SAKU_CHEAT_LOADED__ = true;

  var STORAGE_KEY = "saku_cheat_ui_v1";
  var SPEED_OPTIONS = [2, 3, 5, 10];
  var PARAM_LABELS = ["最大HP", "最大MP", "攻击", "防御", "魔法", "魔防", "敏捷", "幸运"];

  function readPluginParams() {
    var raw = {};
    try {
      if (window.PluginManager && typeof PluginManager.parameters === "function") {
        raw = PluginManager.parameters("SakuCheat") || {};
      }
    } catch (_) {}
    var rate = parseInt(raw.speedRate, 10);
    if (!isFinite(rate) || rate < 2 || rate > 10) rate = 3;
    return {
      ctrlSpeedup: raw.ctrlSpeedup !== "false",
      speedRate: rate,
      startCollapsed: raw.startCollapsed === "true",
    };
  }

  function loadSavedUi(defaults) {
    var base = {
      x: 16,
      y: 16,
      collapsed: defaults.startCollapsed,
      ctrlSpeedup: defaults.ctrlSpeedup,
      speedRate: defaults.speedRate,
      alwaysSpeed: false,
      activeTab: "quick",
    };
    try {
      var text = window.localStorage && localStorage.getItem(STORAGE_KEY);
      if (text) {
        var parsed = JSON.parse(text);
        if (parsed && typeof parsed === "object") {
          if (typeof parsed.x === "number" && isFinite(parsed.x)) base.x = parsed.x;
          if (typeof parsed.y === "number" && isFinite(parsed.y)) base.y = parsed.y;
          if (typeof parsed.collapsed === "boolean") base.collapsed = parsed.collapsed;
          if (typeof parsed.ctrlSpeedup === "boolean") base.ctrlSpeedup = parsed.ctrlSpeedup;
          if (typeof parsed.speedRate === "number" && parsed.speedRate >= 2 && parsed.speedRate <= 10) {
            base.speedRate = parsed.speedRate;
          }
          if (typeof parsed.alwaysSpeed === "boolean") base.alwaysSpeed = parsed.alwaysSpeed;
        }
      }
    } catch (_) {}
    return base;
  }

  var pluginDefaults = readPluginParams();
  var state = loadSavedUi(pluginDefaults);
  state.godMode = false;
  state.oneHitKill = false;
  state.noEncounter = false;
  state.noClip = false;
  state.fastMove = false;
  state.leftCtrlHeld = false;
  state.selectedActorId = 0;
  state.itemTab = "items";
  state.itemQuery = "";
  state.flagTab = "switches";
  state.flagQuery = "";
  state.flagNonZeroOnly = false;

  function saveUi() {
    try {
      if (window.localStorage) {
        localStorage.setItem(
          STORAGE_KEY,
          JSON.stringify({
            x: state.x,
            y: state.y,
            collapsed: state.collapsed,
            ctrlSpeedup: state.ctrlSpeedup,
            speedRate: state.speedRate,
            alwaysSpeed: state.alwaysSpeed,
          })
        );
      }
    } catch (_) {}
  }

  function getActiveSpeed() {
    if (state.alwaysSpeed) return state.speedRate;
    if (state.ctrlSpeedup && state.leftCtrlHeld) return state.speedRate;
    return 1;
  }

  function isInsideOverlay(target) {
    if (!target) return false;
    var el = target.nodeType === 1 ? target : target.parentElement;
    while (el) {
      if (el.id === "saku-cheat-root") return true;
      el = el.parentElement;
    }
    return false;
  }

  function isTypingInOverlay() {
    var active = document.activeElement;
    if (!active || !isInsideOverlay(active)) return false;
    var tag = (active.tagName || "").toUpperCase();
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
  }

  // -------------------------------------------------------------------------
  // Engine Hooks (MV & MZ compatible)
  // -------------------------------------------------------------------------

  var hooksInstalled = false;
  function installHooks() {
    if (hooksInstalled) return;
    if (!window.SceneManager || !window.Game_Player || !window.Game_Battler) return;
    hooksInstalled = true;

    // 1. Speedup via SceneManager.updateScene (keeps 60fps render while multiplying logic ticks)
    if (typeof SceneManager.updateScene === "function") {
      var origUpdateScene = SceneManager.updateScene;
      var inExtraTick = false;
      SceneManager.updateScene = function () {
        origUpdateScene.call(this);
        if (inExtraTick) return;
        var speed = getActiveSpeed();
        if (speed <= 1) return;
        inExtraTick = true;
        try {
          for (var i = 1; i < speed; i++) {
            if (!this._scene || !this._scene.isActive || !this._scene.isActive()) break;
            if (typeof this.isSceneChanging === "function" && this.isSceneChanging()) break;
            origUpdateScene.call(this);
          }
        } finally {
          inExtraTick = false;
        }
      };
    }

    // 2. God mode (prevent HP/MP loss for party actors)
    if (Game_Battler.prototype.gainHp) {
      var origGainHp = Game_Battler.prototype.gainHp;
      Game_Battler.prototype.gainHp = function (value) {
        if (state.godMode && this.isActor && this.isActor() && value < 0) {
          value = 0;
        }
        return origGainHp.call(this, value);
      };
    }
    if (Game_Battler.prototype.setHp) {
      var origSetHp = Game_Battler.prototype.setHp;
      Game_Battler.prototype.setHp = function (hp) {
        if (state.godMode && this.isActor && this.isActor() && hp < 1) {
          hp = Math.max(1, this.mhp || 1);
        }
        return origSetHp.call(this, hp);
      };
    }
    if (Game_Battler.prototype.gainMp) {
      var origGainMp = Game_Battler.prototype.gainMp;
      Game_Battler.prototype.gainMp = function (value) {
        if (state.godMode && this.isActor && this.isActor() && value < 0) {
          value = 0;
        }
        return origGainMp.call(this, value);
      };
    }

    // 3. One-hit kill
    if (window.Game_Action && Game_Action.prototype.executeHpDamage) {
      var origExecHp = Game_Action.prototype.executeHpDamage;
      Game_Action.prototype.executeHpDamage = function (target, value) {
        if (
          state.oneHitKill &&
          this.subject &&
          this.subject() &&
          this.subject().isActor &&
          this.subject().isActor() &&
          target &&
          target.isEnemy &&
          target.isEnemy() &&
          value > 0
        ) {
          value = Math.max(value, target.hp || 999999);
        }
        return origExecHp.call(this, target, value);
      };
    }

    // 4. No random encounters
    if (Game_Player.prototype.executeEncounter) {
      var origEncounter = Game_Player.prototype.executeEncounter;
      Game_Player.prototype.executeEncounter = function () {
        if (state.noEncounter) return false;
        return origEncounter.call(this);
      };
    }

    // 5. No-clip walk through walls
    if (Game_Player.prototype.isDebugThrough) {
      var origThrough = Game_Player.prototype.isDebugThrough;
      Game_Player.prototype.isDebugThrough = function () {
        if (state.noClip) return true;
        return origThrough.call(this);
      };
    }

    // 6. Player move speed boost
    if (Game_Player.prototype.realMoveSpeed) {
      var origMoveSpeed = Game_Player.prototype.realMoveSpeed;
      Game_Player.prototype.realMoveSpeed = function () {
        var base = origMoveSpeed.call(this);
        return state.fastMove ? Math.min(6.5, base + 1.5) : base;
      };
    }

    // 7. Isolate mouse/touch/keyboard events inside overlay so game never reacts to UI clicks
    if (window.TouchInput) {
      var touchMethods = [
        "_onMouseDown",
        "_onMouseMove",
        "_onMouseUp",
        "_onWheel",
        "_onTouchStart",
        "_onTouchMove",
        "_onTouchEnd",
      ];
      for (var t = 0; t < touchMethods.length; t++) {
        (function (name) {
          if (typeof TouchInput[name] === "function") {
            var orig = TouchInput[name];
            TouchInput[name] = function (event) {
              if (event && isInsideOverlay(event.target)) return;
              return orig.call(this, event);
            };
          }
        })(touchMethods[t]);
      }
    }
    if (window.Input) {
      if (typeof Input._onKeyDown === "function") {
        var origKeyDown = Input._onKeyDown;
        Input._onKeyDown = function (event) {
          if (isTypingInOverlay()) return;
          return origKeyDown.call(this, event);
        };
      }
      if (typeof Input._onKeyUp === "function") {
        var origKeyUp = Input._onKeyUp;
        Input._onKeyUp = function (event) {
          if (isTypingInOverlay()) return;
          return origKeyUp.call(this, event);
        };
      }
    }
  }

  // Left Ctrl speedup listener (strictly Left Control key: ControlLeft)
  window.addEventListener(
    "keydown",
    function (e) {
      if (e.code === "ControlLeft" && !isTypingInOverlay()) {
        if (!state.leftCtrlHeld) {
          state.leftCtrlHeld = true;
          updateSpeedBadges();
        }
      }
    },
    true
  );
  window.addEventListener(
    "keyup",
    function (e) {
      if (e.code === "ControlLeft" && state.leftCtrlHeld) {
        state.leftCtrlHeld = false;
        updateSpeedBadges();
      }
    },
    true
  );
  window.addEventListener("blur", function () {
    if (state.leftCtrlHeld) {
      state.leftCtrlHeld = false;
      updateSpeedBadges();
    }
  });

  // -------------------------------------------------------------------------
  // Floating Overlay UI (Always Present, Draggable, Collapsible)
  // -------------------------------------------------------------------------

  var rootEl = null;
  var pillEl = null;
  var panelEl = null;
  var bodyEl = null;
  var toastEl = null;
  var toastTimer = null;
  var speedBadgeEls = [];

  function showToast(msg) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.style.opacity = "1";
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(function () {
      if (toastEl) toastEl.style.opacity = "0";
    }, 1800);
  }

  function updateSpeedBadges() {
    var active = getActiveSpeed();
    for (var i = 0; i < speedBadgeEls.length; i++) {
      var el = speedBadgeEls[i];
      if (!el) continue;
      if (active > 1) {
        el.textContent = "⚡" + active + "x";
        el.className = "sc-speed-badge active";
      } else if (state.ctrlSpeedup) {
        el.textContent = "Ctrl " + state.speedRate + "x";
        el.className = "sc-speed-badge";
      } else {
        el.textContent = "1x";
        el.className = "sc-speed-badge";
      }
    }
  }

  function clampPosition() {
    var maxW = Math.max(80, window.innerWidth - 60);
    var maxH = Math.max(60, window.innerHeight - 40);
    if (state.x < 4) state.x = 4;
    if (state.y < 4) state.y = 4;
    if (state.x > maxW) state.x = maxW;
    if (state.y > maxH) state.y = maxH;
    if (rootEl) {
      rootEl.style.left = state.x + "px";
      rootEl.style.top = state.y + "px";
    }
  }

  function applyCollapsedView() {
    if (!pillEl || !panelEl) return;
    if (state.collapsed) {
      pillEl.style.display = "inline-flex";
      panelEl.style.display = "none";
    } else {
      pillEl.style.display = "none";
      panelEl.style.display = "flex";
      renderActiveTab();
    }
    clampPosition();
    updateSpeedBadges();
  }

  function attachDrag(handleEl, onTap) {
    var dragging = false;
    var moved = false;
    var startX = 0;
    var startY = 0;
    var origX = 0;
    var origY = 0;

    handleEl.addEventListener("mousedown", function (e) {
      if (e.button !== 0) return;
      if (e.target && e.target.tagName === "BUTTON") return;
      e.preventDefault();
      e.stopPropagation();
      dragging = true;
      moved = false;
      startX = e.clientX;
      startY = e.clientY;
      origX = state.x;
      origY = state.y;
    });

    window.addEventListener("mousemove", function (e) {
      if (!dragging) return;
      var dx = e.clientX - startX;
      var dy = e.clientY - startY;
      if (Math.abs(dx) > 4 || Math.abs(dy) > 4) moved = true;
      state.x = origX + dx;
      state.y = origY + dy;
      clampPosition();
    });

    window.addEventListener("mouseup", function () {
      if (!dragging) return;
      dragging = false;
      if (moved) {
        saveUi();
      } else if (typeof onTap === "function") {
        onTap();
      }
    });
  }

  function escapeHtml(str) {
    return String(str == null ? "" : str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function isGameReady() {
    return !!(window.$gameParty && window.$gameActors && window.$gameSwitches && window.$gameVariables);
  }

  function renderQuickTab() {
    var speedBtns = "";
    for (var i = 0; i < SPEED_OPTIONS.length; i++) {
      var r = SPEED_OPTIONS[i];
      speedBtns +=
        '<button type="button" class="sc-chip' +
        (state.speedRate === r ? " on" : "") +
        '" data-speed="' +
        r +
        '">' +
        r +
        "x</button>";
    }

    bodyEl.innerHTML =
      '<div class="sc-sec">' +
      '<div class="sc-sec-title">游戏加速（按住左下角 Ctrl 生效）</div>' +
      '<div class="sc-row">' +
      '<label class="sc-check"><input type="checkbox" id="sc-ctrl-en"' +
      (state.ctrlSpeedup ? " checked" : "") +
      " /> 启用左 Ctrl 加速</label>" +
      '<label class="sc-check"><input type="checkbox" id="sc-always-en"' +
      (state.alwaysSpeed ? " checked" : "") +
      " /> 常驻加速</label>" +
      "</div>" +
      '<div class="sc-row sc-gap">' +
      '<span class="sc-muted">倍率：</span>' +
      speedBtns +
      "</div>" +
      "</div>" +
      '<div class="sc-sec">' +
      '<div class="sc-sec-title">实时修改开关</div>' +
      '<div class="sc-grid2">' +
      '<button type="button" class="sc-toggle' +
      (state.godMode ? " on" : "") +
      '" data-toggle="godMode">无敌锁血</button>' +
      '<button type="button" class="sc-toggle' +
      (state.oneHitKill ? " on" : "") +
      '" data-toggle="oneHitKill">一击必杀</button>' +
      '<button type="button" class="sc-toggle' +
      (state.noEncounter ? " on" : "") +
      '" data-toggle="noEncounter">不遇敌</button>' +
      '<button type="button" class="sc-toggle' +
      (state.noClip ? " on" : "") +
      '" data-toggle="noClip">地图穿墙</button>' +
      '<button type="button" class="sc-toggle' +
      (state.fastMove ? " on" : "") +
      '" data-toggle="fastMove">走路加速</button>' +
      "</div>" +
      "</div>" +
      '<div class="sc-sec">' +
      '<div class="sc-sec-title">快捷动作</div>' +
      '<div class="sc-grid2">' +
      '<button type="button" class="sc-btn" data-act="healAll">全队满血满蓝</button>' +
      '<button type="button" class="sc-btn" data-act="winBattle">战斗直接胜利</button>' +
      '<button type="button" class="sc-btn" data-act="forceSave">强制打开存档</button>' +
      '<button type="button" class="sc-btn" data-act="gotoTitle">返回标题画面</button>' +
      "</div>" +
      "</div>";

    var ctrlCb = bodyEl.querySelector("#sc-ctrl-en");
    if (ctrlCb) {
      ctrlCb.onchange = function () {
        state.ctrlSpeedup = !!ctrlCb.checked;
        saveUi();
        updateSpeedBadges();
      };
    }
    var alwaysCb = bodyEl.querySelector("#sc-always-en");
    if (alwaysCb) {
      alwaysCb.onchange = function () {
        state.alwaysSpeed = !!alwaysCb.checked;
        saveUi();
        updateSpeedBadges();
      };
    }
    var sBtns = bodyEl.querySelectorAll("[data-speed]");
    for (var s = 0; s < sBtns.length; s++) {
      sBtns[s].onclick = function () {
        state.speedRate = parseInt(this.getAttribute("data-speed"), 10) || 3;
        saveUi();
        updateSpeedBadges();
        renderQuickTab();
        showToast("加速倍率已设为 " + state.speedRate + "x");
      };
    }
    var tBtns = bodyEl.querySelectorAll("[data-toggle]");
    for (var t = 0; t < tBtns.length; t++) {
      tBtns[t].onclick = function () {
        var key = this.getAttribute("data-toggle");
        state[key] = !state[key];
        renderQuickTab();
        showToast(this.textContent + (state[key] ? "：已开启" : "：已关闭"));
      };
    }
    var aBtns = bodyEl.querySelectorAll("[data-act]");
    for (var a = 0; a < aBtns.length; a++) {
      aBtns[a].onclick = function () {
        var act = this.getAttribute("data-act");
        if (!isGameReady()) {
          showToast("请先进入游戏存档后再操作");
          return;
        }
        try {
          if (act === "healAll") {
            var members = $gameParty.members();
            for (var m = 0; m < members.length; m++) members[m].recoverAll();
            showToast("全队已恢复满状态");
          } else if (act === "winBattle") {
            if ($gameParty.inBattle() && window.BattleManager) {
              var enemies = $gameTroop.aliveMembers();
              for (var e = 0; e < enemies.length; e++) enemies[e].setHp(0);
              if (typeof BattleManager.checkBattleEnd === "function") BattleManager.checkBattleEnd();
              showToast("已触发战斗胜利");
            } else {
              showToast("当前不在战斗中");
            }
          } else if (act === "forceSave") {
            if (window.SceneManager && window.Scene_Save) {
              SceneManager.push(Scene_Save);
            }
          } else if (act === "gotoTitle") {
            if (window.SceneManager && window.Scene_Title) {
              SceneManager.goto(Scene_Title);
            }
          }
        } catch (err) {
          showToast("执行失败：" + err.message);
        }
      };
    }
  }

  function renderStatsTab() {
    if (!isGameReady()) {
      bodyEl.innerHTML = '<div class="sc-empty">请先读取或开始游戏后再修改属性</div>';
      return;
    }
    var gold = $gameParty.gold();
    var members = $gameParty.members();
    var allActors = [];
    if (window.$dataActors) {
      for (var i = 1; i < $dataActors.length; i++) {
        if ($dataActors[i] && $dataActors[i].name) {
          allActors.push($gameActors.actor(i));
        }
      }
    }
    var list = members.length > 0 ? members : allActors;
    if (!state.selectedActorId && list.length > 0) {
      state.selectedActorId = list[0].actorId();
    }
    var actor = $gameActors.actor(state.selectedActorId) || (list.length > 0 ? list[0] : null);

    var optionsHtml = "";
    var seen = {};
    for (var m = 0; m < members.length; m++) {
      var a = members[m];
      seen[a.actorId()] = true;
      optionsHtml +=
        '<option value="' +
        a.actorId() +
        '"' +
        (actor && actor.actorId() === a.actorId() ? " selected" : "") +
        ">[队] #" +
        a.actorId() +
        " " +
        escapeHtml(a.name()) +
        "</option>";
    }
    for (var j = 0; j < allActors.length; j++) {
      var a2 = allActors[j];
      if (!a2 || seen[a2.actorId()]) continue;
      optionsHtml +=
        '<option value="' +
        a2.actorId() +
        '"' +
        (actor && actor.actorId() === a2.actorId() ? " selected" : "") +
        ">#" +
        a2.actorId() +
        " " +
        escapeHtml(a2.name()) +
        "</option>";
    }

    var actorHtml = "";
    if (actor) {
      var paramInputs = "";
      for (var p = 0; p < 8; p++) {
        paramInputs +=
          '<div class="sc-stat-cell">' +
          "<span>" +
          PARAM_LABELS[p] +
          " (" +
          actor.param(p) +
          ")</span>" +
          '<button type="button" class="sc-mini" data-pidx="' +
          p +
          '" data-padd="50">+50</button>' +
          '<button type="button" class="sc-mini" data-pidx="' +
          p +
          '" data-padd="500">+500</button>' +
          "</div>";
      }
      actorHtml =
        '<div class="sc-sec">' +
        '<div class="sc-sec-title">角色属性</div>' +
        '<div class="sc-row"><select id="sc-actor-sel" class="sc-input">' +
        optionsHtml +
        "</select></div>" +
        '<div class="sc-row sc-gap">' +
        '<span class="sc-muted">等级</span><input id="sc-lv" type="number" class="sc-num" value="' +
        actor.level +
        '" />' +
        '<button type="button" class="sc-mini" id="sc-lv-set">设定</button>' +
        '<button type="button" class="sc-mini" id="sc-lv-max">满级</button>' +
        '<button type="button" class="sc-mini" id="sc-all-skills">全技能</button>' +
        "</div>" +
        '<div class="sc-row sc-gap">' +
        '<span class="sc-muted">HP ' +
        actor.hp +
        "/" +
        actor.mhp +
        " · MP " +
        actor.mp +
        "/" +
        actor.mmp +
        "</span>" +
        '<button type="button" class="sc-mini" id="sc-actor-heal">回满</button>' +
        "</div>" +
        '<div class="sc-stat-grid">' +
        paramInputs +
        "</div>" +
        "</div>";
    }

    bodyEl.innerHTML =
      '<div class="sc-sec">' +
      '<div class="sc-sec-title">金钱（当前：' +
      gold +
      "）</div>" +
      '<div class="sc-row sc-gap">' +
      '<input id="sc-gold-val" type="number" class="sc-input" value="' +
      gold +
      '" />' +
      '<button type="button" class="sc-mini" id="sc-gold-set">设定</button>' +
      "</div>" +
      '<div class="sc-row sc-gap">' +
      '<button type="button" class="sc-chip" data-gold-add="10000">+1万</button>' +
      '<button type="button" class="sc-chip" data-gold-add="1000000">+100万</button>' +
      '<button type="button" class="sc-chip" data-gold-set="99999999">拉满</button>' +
      "</div>" +
      "</div>" +
      actorHtml;

    var goldSetBtn = bodyEl.querySelector("#sc-gold-set");
    if (goldSetBtn) {
      goldSetBtn.onclick = function () {
        var v = parseInt(bodyEl.querySelector("#sc-gold-val").value, 10);
        if (isFinite(v)) {
          $gameParty.gainGold(v - $gameParty.gold());
          renderStatsTab();
          showToast("金钱已设为 " + $gameParty.gold());
        }
      };
    }
    var gAdd = bodyEl.querySelectorAll("[data-gold-add]");
    for (var ga = 0; ga < gAdd.length; ga++) {
      gAdd[ga].onclick = function () {
        $gameParty.gainGold(parseInt(this.getAttribute("data-gold-add"), 10));
        renderStatsTab();
        showToast("当前金钱：" + $gameParty.gold());
      };
    }
    var gSet = bodyEl.querySelectorAll("[data-gold-set]");
    for (var gs = 0; gs < gSet.length; gs++) {
      gSet[gs].onclick = function () {
        var v = parseInt(this.getAttribute("data-gold-set"), 10);
        $gameParty.gainGold(v - $gameParty.gold());
        renderStatsTab();
        showToast("金钱已拉满");
      };
    }
    var sel = bodyEl.querySelector("#sc-actor-sel");
    if (sel) {
      sel.onchange = function () {
        state.selectedActorId = parseInt(sel.value, 10) || 1;
        renderStatsTab();
      };
    }
    if (actor) {
      var lvBtn = bodyEl.querySelector("#sc-lv-set");
      if (lvBtn) {
        lvBtn.onclick = function () {
          var lv = parseInt(bodyEl.querySelector("#sc-lv").value, 10);
          if (isFinite(lv) && lv >= 1) {
            actor.changeLevel(lv, false);
            actor.recoverAll();
            renderStatsTab();
            showToast(actor.name() + " 等级已设为 " + actor.level);
          }
        };
      }
      var maxBtn = bodyEl.querySelector("#sc-lv-max");
      if (maxBtn) {
        maxBtn.onclick = function () {
          actor.changeLevel(actor.maxLevel(), false);
          actor.recoverAll();
          renderStatsTab();
          showToast(actor.name() + " 已满级");
        };
      }
      var healBtn = bodyEl.querySelector("#sc-actor-heal");
      if (healBtn) {
        healBtn.onclick = function () {
          actor.recoverAll();
          renderStatsTab();
          showToast(actor.name() + " 状态已回满");
        };
      }
      var skillBtn = bodyEl.querySelector("#sc-all-skills");
      if (skillBtn) {
        skillBtn.onclick = function () {
          var cnt = 0;
          if (window.$dataSkills) {
            for (var k = 1; k < $dataSkills.length; k++) {
              if ($dataSkills[k] && $dataSkills[k].name) {
                actor.learnSkill(k);
                cnt++;
              }
            }
          }
          showToast("已习得 " + cnt + " 项技能");
        };
      }
      var pBtns = bodyEl.querySelectorAll("[data-pidx]");
      for (var pb = 0; pb < pBtns.length; pb++) {
        pBtns[pb].onclick = function () {
          var idx = parseInt(this.getAttribute("data-pidx"), 10);
          var add = parseInt(this.getAttribute("data-padd"), 10);
          actor.addParam(idx, add);
          if (idx === 0 || idx === 1) actor.recoverAll();
          renderStatsTab();
          showToast(PARAM_LABELS[idx] + " +" + add);
        };
      }
    }
  }

  function renderItemsTab() {
    if (!isGameReady()) {
      bodyEl.innerHTML = '<div class="sc-empty">请先读取或开始游戏后再修改物品</div>';
      return;
    }
    var dbArr =
      state.itemTab === "weapons"
        ? window.$dataWeapons
        : state.itemTab === "armors"
        ? window.$dataArmors
        : window.$dataItems;
    var q = (state.itemQuery || "").trim().toLowerCase();
    var matched = [];
    if (dbArr) {
      for (var i = 1; i < dbArr.length; i++) {
        var it = dbArr[i];
        if (!it || !it.name) continue;
        if (q && it.name.toLowerCase().indexOf(q) === -1 && String(it.id).indexOf(q) === -1) continue;
        matched.push(it);
      }
    }

    var rowsHtml = "";
    var limit = Math.min(matched.length, 100);
    for (var k = 0; k < limit; k++) {
      var item = matched[k];
      var num = $gameParty.numItems(item);
      rowsHtml +=
        '<div class="sc-list-row">' +
        '<span class="sc-name" title="' +
        escapeHtml(item.name) +
        '">#' +
        item.id +
        " " +
        escapeHtml(item.name) +
        "</span>" +
        '<span class="sc-count">' +
        num +
        "</span>" +
        '<button type="button" class="sc-mini" data-iid="' +
        item.id +
        '" data-delta="-1">-1</button>' +
        '<button type="button" class="sc-mini" data-iid="' +
        item.id +
        '" data-delta="1">+1</button>' +
        '<button type="button" class="sc-mini" data-iid="' +
        item.id +
        '" data-delta="10">+10</button>' +
        '<button type="button" class="sc-mini" data-iid="' +
        item.id +
        '" data-delta="99">+99</button>' +
        "</div>";
    }
    if (matched.length === 0) {
      rowsHtml = '<div class="sc-empty">没有匹配的物品</div>';
    } else if (matched.length > limit) {
      rowsHtml += '<div class="sc-muted">仅展示前 100 条（共 ' + matched.length + " 条），请输入关键词缩小范围</div>";
    }

    bodyEl.innerHTML =
      '<div class="sc-row sc-gap">' +
      '<button type="button" class="sc-chip' +
      (state.itemTab === "items" ? " on" : "") +
      '" data-itab="items">道具</button>' +
      '<button type="button" class="sc-chip' +
      (state.itemTab === "weapons" ? " on" : "") +
      '" data-itab="weapons">武器</button>' +
      '<button type="button" class="sc-chip' +
      (state.itemTab === "armors" ? " on" : "") +
      '" data-itab="armors">防具</button>' +
      '<button type="button" class="sc-mini" id="sc-items-all99" style="margin-left:auto">当前列表全+99</button>' +
      "</div>" +
      '<div class="sc-row"><input id="sc-item-q" class="sc-input" placeholder="搜索物品名称或 ID…" value="' +
      escapeHtml(state.itemQuery) +
      '" /></div>' +
      '<div class="sc-list">' +
      rowsHtml +
      "</div>";

    var subBtns = bodyEl.querySelectorAll("[data-itab]");
    for (var s = 0; s < subBtns.length; s++) {
      subBtns[s].onclick = function () {
        state.itemTab = this.getAttribute("data-itab");
        renderItemsTab();
      };
    }
    var qInput = bodyEl.querySelector("#sc-item-q");
    if (qInput) {
      qInput.oninput = function () {
        state.itemQuery = qInput.value;
        var pos = qInput.selectionStart;
        renderItemsTab();
        var next = bodyEl.querySelector("#sc-item-q");
        if (next) {
          next.focus();
          if (typeof pos === "number") next.setSelectionRange(pos, pos);
        }
      };
    }
    var all99 = bodyEl.querySelector("#sc-items-all99");
    if (all99) {
      all99.onclick = function () {
        for (var m = 0; m < matched.length; m++) {
          $gameParty.gainItem(matched[m], 99);
        }
        renderItemsTab();
        showToast("已为 " + matched.length + " 项各增加 99");
      };
    }
    var dBtns = bodyEl.querySelectorAll("[data-iid]");
    for (var d = 0; d < dBtns.length; d++) {
      dBtns[d].onclick = function () {
        var id = parseInt(this.getAttribute("data-iid"), 10);
        var delta = parseInt(this.getAttribute("data-delta"), 10);
        if (dbArr && dbArr[id]) {
          $gameParty.gainItem(dbArr[id], delta);
          renderItemsTab();
        }
      };
    }
  }

  function renderFlagsTab() {
    if (!isGameReady() || !window.$dataSystem) {
      bodyEl.innerHTML = '<div class="sc-empty">请先读取或开始游戏后再修改开关/变量</div>';
      return;
    }
    var isSwitch = state.flagTab === "switches";
    var names = isSwitch ? $dataSystem.switches || [] : $dataSystem.variables || [];
    var q = (state.flagQuery || "").trim().toLowerCase();
    var matched = [];
    for (var i = 1; i < names.length; i++) {
      var name = names[i] || "";
      var val = isSwitch ? $gameSwitches.value(i) : $gameVariables.value(i);
      if (state.flagNonZeroOnly) {
        if (isSwitch && !val) continue;
        if (!isSwitch && (!val || val === 0)) continue;
      }
      if (q && name.toLowerCase().indexOf(q) === -1 && String(i).indexOf(q) === -1) continue;
      matched.push({ id: i, name: name, val: val });
    }

    var rowsHtml = "";
    var limit = Math.min(matched.length, 100);
    for (var k = 0; k < limit; k++) {
      var row = matched[k];
      var label = "#" + row.id + " " + (row.name || "(未命名)");
      if (isSwitch) {
        rowsHtml +=
          '<div class="sc-list-row">' +
          '<span class="sc-name" title="' +
          escapeHtml(label) +
          '">' +
          escapeHtml(label) +
          "</span>" +
          '<button type="button" class="sc-chip' +
          (row.val ? " on" : "") +
          '" data-sw="' +
          row.id +
          '">' +
          (row.val ? "ON" : "OFF") +
          "</button>" +
          "</div>";
      } else {
        rowsHtml +=
          '<div class="sc-list-row">' +
          '<span class="sc-name" title="' +
          escapeHtml(label) +
          '">' +
          escapeHtml(label) +
          "</span>" +
          '<input class="sc-num" data-var-input="' +
          row.id +
          '" value="' +
          escapeHtml(row.val) +
          '" />' +
          '<button type="button" class="sc-mini" data-var-set="' +
          row.id +
          '">改</button>' +
          "</div>";
      }
    }
    if (matched.length === 0) {
      rowsHtml = '<div class="sc-empty">没有匹配的条目</div>';
    } else if (matched.length > limit) {
      rowsHtml += '<div class="sc-muted">仅展示前 100 条（共 ' + matched.length + " 条），请输入关键词缩小范围</div>";
    }

    bodyEl.innerHTML =
      '<div class="sc-row sc-gap">' +
      '<button type="button" class="sc-chip' +
      (isSwitch ? " on" : "") +
      '" data-ftab="switches">开关</button>' +
      '<button type="button" class="sc-chip' +
      (!isSwitch ? " on" : "") +
      '" data-ftab="variables">变量</button>' +
      '<label class="sc-check" style="margin-left:auto"><input type="checkbox" id="sc-fnz"' +
      (state.flagNonZeroOnly ? " checked" : "") +
      " /> 仅已开/非零</label>" +
      "</div>" +
      '<div class="sc-row"><input id="sc-flag-q" class="sc-input" placeholder="搜索编号或名称（如 好感 / CG / 回想）…" value="' +
      escapeHtml(state.flagQuery) +
      '" /></div>' +
      '<div class="sc-list">' +
      rowsHtml +
      "</div>";

    var fBtns = bodyEl.querySelectorAll("[data-ftab]");
    for (var f = 0; f < fBtns.length; f++) {
      fBtns[f].onclick = function () {
        state.flagTab = this.getAttribute("data-ftab");
        renderFlagsTab();
      };
    }
    var nz = bodyEl.querySelector("#sc-fnz");
    if (nz) {
      nz.onchange = function () {
        state.flagNonZeroOnly = !!nz.checked;
        renderFlagsTab();
      };
    }
    var fq = bodyEl.querySelector("#sc-flag-q");
    if (fq) {
      fq.oninput = function () {
        state.flagQuery = fq.value;
        var pos = fq.selectionStart;
        renderFlagsTab();
        var next = bodyEl.querySelector("#sc-flag-q");
        if (next) {
          next.focus();
          if (typeof pos === "number") next.setSelectionRange(pos, pos);
        }
      };
    }
    var swBtns = bodyEl.querySelectorAll("[data-sw]");
    for (var sw = 0; sw < swBtns.length; sw++) {
      swBtns[sw].onclick = function () {
        var id = parseInt(this.getAttribute("data-sw"), 10);
        var nextVal = !$gameSwitches.value(id);
        $gameSwitches.setValue(id, nextVal);
        renderFlagsTab();
        showToast("开关 #" + id + " → " + (nextVal ? "ON" : "OFF"));
      };
    }
    var vBtns = bodyEl.querySelectorAll("[data-var-set]");
    for (var vb = 0; vb < vBtns.length; vb++) {
      vbBtnBind(vBtns[vb]);
    }
  }

  function vbBtnBind(btn) {
    var id = parseInt(btn.getAttribute("data-var-set"), 10);
    var inp = bodyEl.querySelector('[data-var-input="' + id + '"]');
    function applyVar() {
      if (!inp) return;
      var raw = inp.value.trim();
      var num = Number(raw);
      var finalVal = raw !== "" && isFinite(num) ? num : raw;
      $gameVariables.setValue(id, finalVal);
      showToast("变量 #" + id + " → " + finalVal);
    }
    btn.onclick = applyVar;
    if (inp) {
      inp.onkeydown = function (e) {
        if (e.key === "Enter") applyVar();
      };
    }
  }

  function renderActiveTab() {
    if (!bodyEl) return;
    var tabs = panelEl.querySelectorAll("[data-tab]");
    for (var i = 0; i < tabs.length; i++) {
      var name = tabs[i].getAttribute("data-tab");
      tabs[i].className = "sc-tab" + (state.activeTab === name ? " on" : "");
    }
    if (state.activeTab === "stats") renderStatsTab();
    else if (state.activeTab === "items") renderItemsTab();
    else if (state.activeTab === "flags") renderFlagsTab();
    else renderQuickTab();
  }

  function mountUi() {
    if (rootEl || !document.body) return;

    var style = document.createElement("style");
    style.id = "saku-cheat-style";
    style.textContent =
      "#saku-cheat-root{position:fixed;z-index:2147483647;font-family:'Microsoft YaHei',system-ui,sans-serif;font-size:12px;color:#e8edf7;user-select:none;line-height:1.4}" +
      "#saku-cheat-root *{box-sizing:border-box}" +
      ".sc-pill{display:inline-flex;align-items:center;gap:6px;padding:6px 11px;border-radius:999px;background:rgba(16,20,28,.86);border:1px solid rgba(116,164,255,.55);box-shadow:0 4px 16px rgba(0,0,0,.45);cursor:move;font-weight:600;backdrop-filter:blur(6px)}" +
      ".sc-pill:hover{border-color:#7fb0ff;background:rgba(22,28,40,.94)}" +
      ".sc-panel{width:348px;max-height:460px;display:flex;flex-direction:column;border-radius:12px;background:rgba(15,18,26,.92);border:1px solid rgba(255,255,255,.16);box-shadow:0 12px 32px rgba(0,0,0,.6);backdrop-filter:blur(8px);overflow:hidden}" +
      ".sc-head{display:flex;align-items:center;gap:6px;padding:8px 10px;background:rgba(28,35,50,.9);border-bottom:1px solid rgba(255,255,255,.1);cursor:move}" +
      ".sc-title{font-weight:700;font-size:13px;margin-right:auto}" +
      ".sc-speed-badge{padding:1px 7px;border-radius:999px;font-size:11px;background:rgba(255,255,255,.1);color:#b9c7df}" +
      ".sc-speed-badge.active{background:#f59e0b;color:#111;font-weight:700}" +
      ".sc-icon-btn{width:24px;height:22px;border-radius:6px;border:1px solid rgba(255,255,255,.2);background:rgba(255,255,255,.08);color:#fff;cursor:pointer;font-weight:700;padding:0}" +
      ".sc-icon-btn:hover{background:rgba(255,255,255,.2)}" +
      ".sc-tabs{display:flex;border-bottom:1px solid rgba(255,255,255,.1);background:rgba(20,24,34,.85)}" +
      ".sc-tab{flex:1;padding:7px 4px;border:none;background:transparent;color:#9eb0cc;cursor:pointer;font-size:12px;font-weight:600;border-bottom:2px solid transparent}" +
      ".sc-tab.on{color:#fff;border-bottom-color:#60a5fa;background:rgba(96,165,250,.1)}" +
      ".sc-body{padding:10px;overflow-y:auto;flex:1;display:flex;flex-direction:column;gap:10px}" +
      ".sc-sec{display:flex;flex-direction:column;gap:6px;padding:8px;border-radius:8px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.08)}" +
      ".sc-sec-title{font-size:11px;color:#93c5fd;font-weight:700}" +
      ".sc-row{display:flex;align-items:center;flex-wrap:wrap;gap:6px}" +
      ".sc-gap{gap:6px}" +
      ".sc-grid2{display:grid;grid-template-columns:1fr 1fr;gap:6px}" +
      ".sc-toggle,.sc-btn,.sc-chip,.sc-mini{border-radius:6px;border:1px solid rgba(255,255,255,.18);background:rgba(255,255,255,.07);color:#e8edf7;cursor:pointer;font-size:12px;padding:5px 8px}" +
      ".sc-toggle.on,.sc-chip.on{background:rgba(59,130,246,.32);border-color:#60a5fa;color:#fff;font-weight:600}" +
      ".sc-mini{padding:2px 6px;font-size:11px}" +
      ".sc-toggle:hover,.sc-btn:hover,.sc-chip:hover,.sc-mini:hover{background:rgba(255,255,255,.16)}" +
      ".sc-input,.sc-num{background:rgba(8,10,16,.85);border:1px solid rgba(255,255,255,.2);border-radius:6px;color:#fff;padding:4px 7px;font-size:12px;user-select:text}" +
      ".sc-input{flex:1;min-width:80px;width:100%}" +
      ".sc-num{width:70px}" +
      ".sc-check{display:inline-flex;align-items:center;gap:4px;cursor:pointer;font-size:12px}" +
      ".sc-muted{color:#94a3b8;font-size:11px}" +
      ".sc-empty{padding:18px 8px;text-align:center;color:#94a3b8}" +
      ".sc-stat-grid{display:grid;grid-template-columns:1fr;gap:4px}" +
      ".sc-stat-cell{display:flex;align-items:center;gap:5px;padding:3px 0;border-bottom:1px dashed rgba(255,255,255,.07)}" +
      ".sc-stat-cell span{flex:1;font-size:11.5px}" +
      ".sc-list{display:flex;flex-direction:column;gap:4px;max-height:260px;overflow-y:auto}" +
      ".sc-list-row{display:flex;align-items:center;gap:4px;padding:3px 4px;border-radius:5px;background:rgba(255,255,255,.03)}" +
      ".sc-name{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:11.5px}" +
      ".sc-count{min-width:26px;text-align:right;color:#93c5fd;font-weight:700;font-size:11.5px}" +
      ".sc-toast{position:absolute;left:50%;bottom:8px;transform:translateX(-50%);padding:4px 10px;border-radius:999px;background:rgba(15,23,42,.95);border:1px solid #60a5fa;color:#fff;font-size:11px;pointer-events:none;opacity:0;transition:opacity .18s;white-space:nowrap}";
    document.head.appendChild(style);

    rootEl = document.createElement("div");
    rootEl.id = "saku-cheat-root";

    pillEl = document.createElement("div");
    pillEl.className = "sc-pill";
    pillEl.title = "拖动移动位置 · 点击展开实时修改器";
    pillEl.innerHTML = '<span>🛠 修改器</span><span class="sc-speed-badge"></span>';

    panelEl = document.createElement("div");
    panelEl.className = "sc-panel";
    panelEl.innerHTML =
      '<div class="sc-head">' +
      '<span class="sc-title">🛠 Saku 实时修改器</span>' +
      '<span class="sc-speed-badge"></span>' +
      '<button type="button" class="sc-icon-btn" id="sc-min-btn" title="化小为悬浮球">—</button>' +
      "</div>" +
      '<div class="sc-tabs">' +
      '<button type="button" class="sc-tab" data-tab="quick">常用</button>' +
      '<button type="button" class="sc-tab" data-tab="stats">属性</button>' +
      '<button type="button" class="sc-tab" data-tab="items">物品</button>' +
      '<button type="button" class="sc-tab" data-tab="flags">开关/变量</button>' +
      "</div>" +
      '<div class="sc-body"></div>' +
      '<div class="sc-toast"></div>';

    rootEl.appendChild(pillEl);
    rootEl.appendChild(panelEl);
    document.body.appendChild(rootEl);

    bodyEl = panelEl.querySelector(".sc-body");
    toastEl = panelEl.querySelector(".sc-toast");
    speedBadgeEls = [pillEl.querySelector(".sc-speed-badge"), panelEl.querySelector(".sc-speed-badge")];

    // Prevent mouse/wheel events from leaking to the game canvas
    ["mousedown", "pointerdown", "touchstart", "wheel"].forEach(function (evName) {
      rootEl.addEventListener(evName, function (e) {
        e.stopPropagation();
      });
    });

    attachDrag(pillEl, function () {
      state.collapsed = false;
      saveUi();
      applyCollapsedView();
    });

    attachDrag(panelEl.querySelector(".sc-head"), null);

    panelEl.querySelector("#sc-min-btn").onclick = function (e) {
      e.stopPropagation();
      state.collapsed = true;
      saveUi();
      applyCollapsedView();
    };

    var tabBtns = panelEl.querySelectorAll("[data-tab]");
    for (var i = 0; i < tabBtns.length; i++) {
      tabBtns[i].onclick = function () {
        state.activeTab = this.getAttribute("data-tab");
        renderActiveTab();
      };
    }

    window.addEventListener("resize", clampPosition);
    applyCollapsedView();
  }

  function boot() {
    installHooks();
    mountUi();
    if (!hooksInstalled || !rootEl) {
      setTimeout(boot, 200);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
