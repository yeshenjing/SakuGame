# ==============================================================================
# SakuGame Live Cheat & Hot-Reload Translation Bridge for RPG Maker VX Ace
# Target runtime: RGSS3 embedded Ruby 1.9.2 (zero stdlib dependencies)
# ==============================================================================

module SakuCheat
  SAKU_TOKEN = "__SAKU_TOKEN__"
  SAKU_INIT_CTRL_SPEEDUP = __SAKU_CTRL_SPEEDUP__
  SAKU_INIT_SPEED_RATE = __SAKU_SPEED_RATE__

  IPC_DIR = ".saku/cheat_ipc"
  STATE_PATH = ".saku/cheat_ipc/state.json"
  STATE_TMP = ".saku/cheat_ipc/state.tmp"
  CMD_PATH = ".saku/cheat_ipc/cmd.json"
  TRANS_PATH = ".saku/cheat_ipc/translations.tsv"

  CMD_NAMES = {
    0 => "无", 101 => "显示文章", 401 => "文章内容", 102 => "显示选项",
    402 => "选项分支", 403 => "选项取消", 103 => "数值输入", 104 => "物品选择",
    105 => "滚动文字", 108 => "注释", 408 => "注释续行", 111 => "条件分歧",
    411 => "否则", 412 => "分歧结束", 112 => "循环", 413 => "循环结束",
    113 => "跳出循环", 115 => "中止事件", 117 => "公共事件", 118 => "标签",
    119 => "跳转至标签", 121 => "控制开关", 122 => "控制变量",
    123 => "控制独立开关", 124 => "控制计时器", 125 => "增减金钱",
    126 => "增减物品", 127 => "增减武器", 128 => "增减防具", 129 => "增减队员",
    201 => "传送玩家", 203 => "设置事件位置", 205 => "设置移动路径",
    211 => "更改透明状态", 212 => "显示动画", 213 => "显示气泡图标",
    214 => "暂时消除事件", 221 => "淡出屏幕", 222 => "淡入屏幕",
    223 => "更改画面色调", 224 => "闪烁画面", 225 => "震动画面", 230 => "等待",
    231 => "显示图片", 232 => "移动图片", 235 => "消除图片", 241 => "播放 BGM",
    242 => "淡出 BGM", 245 => "播放 BGS", 246 => "淡出效果音", 249 => "播放 ME",
    250 => "播放 SE", 251 => "停止 SE", 301 => "战斗处理", 302 => "商店处理",
    311 => "增减 HP", 312 => "增减 MP", 313 => "更改状态", 314 => "完全恢复",
    315 => "增减经验值", 316 => "增减等级", 317 => "增减能力值",
    318 => "增减技能", 351 => "打开菜单", 352 => "打开存档", 353 => "游戏结束",
    354 => "返回标题", 355 => "脚本", 655 => "脚本续行"
  }

  # ----------------------------------------------------------------------------
  # Minimal Pure-Ruby 1.9 JSON Serializer & Parser
  # ----------------------------------------------------------------------------
  module MiniJson
    def self.encode(obj)
      case obj
      when nil then "null"
      when true then "true"
      when false then "false"
      when Integer then obj.to_s
      when Float
        (obj.nan? || obj.infinite?) ? "0" : obj.to_s
      when String
        encode_str(obj)
      when Symbol
        encode_str(obj.to_s)
      when Array
        "[" + obj.map { |v| encode(v) }.join(",") + "]"
      when Hash
        pairs = []
        obj.each { |k, v| pairs << (encode_str(k.to_s) + ":" + encode(v)) }
        "{" + pairs.join(",") + "}"
      else
        encode_str(obj.to_s)
      end
    end

    def self.encode_str(s)
      str = s.to_s.dup
      begin
        str.force_encoding("UTF-8") if str.respond_to?(:force_encoding)
      rescue Exception
      end
      out = '"'
      str.each_char do |ch|
        case ch
        when '"' then out << '\"'
        when '\\' then out << '\\\\'
        when "\n" then out << '\n'
        when "\r" then out << '\r'
        when "\t" then out << '\t'
        when "\b" then out << '\b'
        when "\f" then out << '\f'
        else
          ord = ch.ord rescue 32
          if ord < 0x20
            out << sprintf('\u%04x', ord)
          else
            out << ch
          end
        end
      end
      out << '"'
      out
    end

    class Parser
      def initialize(src)
        @s = src.to_s
        begin
          @s.force_encoding("UTF-8") if @s.respond_to?(:force_encoding)
        rescue Exception
        end
        @i = 0
        @n = @s.length
      end

      def parse
        skip_ws
        parse_value
      end

      def skip_ws
        while @i < @n
          c = @s[@i]
          break unless c == " " || c == "\t" || c == "\r" || c == "\n"
          @i += 1
        end
      end

      def parse_value
        skip_ws
        return nil if @i >= @n
        c = @s[@i]
        case c
        when "{" then parse_object
        when "[" then parse_array
        when '"' then parse_string
        when "t"
          @i += 4
          true
        when "f"
          @i += 5
          false
        when "n"
          @i += 4
          nil
        else
          parse_number
        end
      end

      def parse_object
        @i += 1
        h = {}
        skip_ws
        if @i < @n && @s[@i] == "}"
          @i += 1
          return h
        end
        while @i < @n
          skip_ws
          k = parse_string
          skip_ws
          @i += 1 if @i < @n && @s[@i] == ":"
          v = parse_value
          h[k] = v
          skip_ws
          if @i < @n && @s[@i] == ","
            @i += 1
          elsif @i < @n && @s[@i] == "}"
            @i += 1
            break
          else
            break
          end
        end
        h
      end

      def parse_array
        @i += 1
        a = []
        skip_ws
        if @i < @n && @s[@i] == "]"
          @i += 1
          return a
        end
        while @i < @n
          a << parse_value
          skip_ws
          if @i < @n && @s[@i] == ","
            @i += 1
          elsif @i < @n && @s[@i] == "]"
            @i += 1
            break
          else
            break
          end
        end
        a
      end

      def parse_string
        @i += 1 if @i < @n && @s[@i] == '"'
        out = ""
        while @i < @n
          c = @s[@i]
          @i += 1
          if c == '"'
            break
          elsif c == "\\" && @i < @n
            esc = @s[@i]
            @i += 1
            case esc
            when '"' then out << '"'
            when "\\" then out << "\\"
            when "/" then out << "/"
            when "b" then out << "\b"
            when "f" then out << "\f"
            when "n" then out << "\n"
            when "r" then out << "\r"
            when "t" then out << "\t"
            when "u"
              hex = @s[@i, 4]
              @i += 4
              code = hex.to_i(16)
              out << ([code].pack("U") rescue "?")
            else
              out << esc
            end
          else
            out << c
          end
        end
        out
      end

      def parse_number
        start = @i
        while @i < @n
          c = @s[@i]
          break unless (c >= "0" && c <= "9") || c == "-" || c == "+" || c == "." || c == "e" || c == "E"
          @i += 1
        end
        tok = @s[start...@i]
        (tok.include?(".") || tok.include?("e") || tok.include?("E")) ? tok.to_f : tok.to_i
      end
    end

    def self.decode(str)
      Parser.new(str).parse
    rescue Exception
      nil
    end
  end

  # ----------------------------------------------------------------------------
  # State & Helpers
  # ----------------------------------------------------------------------------
  class << self
    attr_accessor :toggles, :locks, :trans_enabled, :trans_count, :in_draw_text

    def init
      return if @initialized
      @initialized = true
      @frame_counter = 0
      @last_cmd_seq = 0
      @pending_query_result = nil
      @pending_toast = ""
      @trans_enabled = true
      @trans_count = 0
      @trans_map = {}
      @trans_trim = {}
      @in_draw_text = false
      @left_ctrl_held = false
      @active_speed = 1

      @toggles = {
        "ctrlSpeedup" => !!SAKU_INIT_CTRL_SPEEDUP,
        "speedRate" => (SAKU_INIT_SPEED_RATE.to_i > 0 ? SAKU_INIT_SPEED_RATE.to_i : 3),
        "alwaysSpeed" => false,
        "moveSpeedAdd" => 0.0,
        "expRate" => 1.0,
        "fontSizeOffset" => 0,
        "godMode" => false,
        "oneHitKill" => false,
        "noEncounter" => false,
        "encounterEnabled" => true,
        "noClip" => false,
        "fastMove" => false,
        "clickTeleport" => false,
        "menuEnabled" => true,
        "saveEnabled" => true,
        "formationEnabled" => true,
        "showFollowers" => true,
        "alwaysDash" => false,
        "unlockEquip" => false,
        "unlockChoices" => false,
        "touchMove" => false,
        "hpLock" => false,
        "hpLockVal" => 0,
        "hpLockMax" => false,
        "mpLock" => false,
        "mpLockVal" => 0,
        "mpLockMax" => false,
        "tpLock" => false,
        "tpLockVal" => 0,
        "tpLockMax" => false
      }
      @locks = { "gold" => nil, "switches" => {}, "variables" => {} }

      begin
        @get_async_key = Win32API.new("user32", "GetAsyncKeyState", "i", "i")
      rescue Exception
        @get_async_key = nil
      end

      apply_chinese_font_fallback
      load_translations_tsv
      write_state_file
    end

    def clamp_val(v, lo, hi)
      v = lo if v < lo
      v = hi if v > hi
      v
    end

    def apply_chinese_font_fallback
      begin
        fonts = ["Microsoft YaHei", "Microsoft JhengHei", "SimHei", "MS Gothic", "VL Gothic"]
        if Font.default_name.is_a?(Array)
          Font.default_name = (fonts + Font.default_name).uniq
        elsif Font.default_name.is_a?(String)
          Font.default_name = (fonts + [Font.default_name]).uniq
        else
          Font.default_name = fonts
        end
      rescue Exception
      end
    end

    def unescape_tsv(s)
      return "" unless s
      out = ""
      i = 0
      n = s.length
      while i < n
        c = s[i]
        if c == "\\" && i + 1 < n
          nxt = s[i + 1]
          case nxt
          when "n" then out << "\n"; i += 2
          when "r" then out << "\r"; i += 2
          when "t" then out << "\t"; i += 2
          when "\\" then out << "\\"; i += 2
          else
            out << c; i += 1
          end
        else
          out << c; i += 1
        end
      end
      out
    end

    def load_translations_tsv
      map = {}
      trim_map = {}
      if File.exist?(TRANS_PATH)
        begin
          File.open(TRANS_PATH, "rb:UTF-8") do |f|
            f.each_line do |line|
              line = line.sub(/\r?\n\z/, "")
              next if line.empty?
              tab = line.index("\t")
              next unless tab
              src = unescape_tsv(line[0...tab])
              dst = unescape_tsv(line[(tab + 1)..-1])
              next if src.empty? || dst.empty?
              map[src] = dst
              tr = src.strip
              trim_map[tr] = dst unless tr.empty? || trim_map.key?(tr)
            end
          end
        rescue Exception
        end
      end
      @trans_map = map
      @trans_trim = trim_map
      @trans_count = map.size
    end

    def translate_text(text)
      return text unless @trans_enabled && @trans_count > 0
      return text unless text.is_a?(String) && !text.empty?
      s = text
      begin
        s = text.dup.force_encoding("UTF-8") if text.respond_to?(:force_encoding)
      rescue Exception
      end
      hit = @trans_map[s]
      return hit if hit
      if s.include?("\n")
        changed = false
        lines = s.split("\n", -1).map do |ln|
          h = @trans_map[ln]
          if h
            changed = true
            h
          else
            lt = ln.strip
            ht = (!lt.empty? ? @trans_trim[lt] : nil)
            if ht
              changed = true
              ln.sub(lt, ht)
            else
              ln
            end
          end
        end
        return lines.join("\n") if changed
      end
      trimmed = s.strip
      if !trimmed.empty?
        ht = @trans_trim[trimmed]
        return s.sub(trimmed, ht) if ht
      end
      text
    rescue Exception
      text
    end

    def game_ready?
      !!(defined?($game_party) && $game_party && defined?($game_map) && $game_map && defined?($game_player) && $game_player)
    end

    def current_map_name
      return "" unless game_ready?
      begin
        dn = $game_map.display_name.to_s
        return dn unless dn.empty?
        if defined?($data_mapinfos) && $data_mapinfos && $data_mapinfos[$game_map.map_id]
          return $data_mapinfos[$game_map.map_id].name.to_s
        end
      rescue Exception
      end
      ""
    end

    def current_scene_name
      begin
        return SceneManager.scene.class.name.to_s if defined?(SceneManager) && SceneManager.scene
      rescue Exception
      end
      ""
    end

    def update_frame
      init unless @initialized
      @frame_counter += 1
      begin
        update_speed_and_ctrl
        apply_frame_locks_and_toggles if game_ready?
      rescue Exception
      end

      acted = false
      if (@frame_counter % 10) == 0
        acted = poll_commands_file
      end
      if acted || (@frame_counter % 15) == 0
        write_state_file
      end
    end

    def update_speed_and_ctrl
      held = false
      if @get_async_key
        begin
          held = (@get_async_key.call(0xA2) & 0x8000) != 0
        rescue Exception
          held = false
        end
      end
      @left_ctrl_held = held
      rate = clamp_val(@toggles["speedRate"].to_i, 1, 8)
      active = (@toggles["alwaysSpeed"] || (@toggles["ctrlSpeedup"] && held)) ? rate : 1
      if active != @active_speed
        @active_speed = active
        begin
          Graphics.frame_rate = clamp_val(60 * active, 60, 480)
        rescue Exception
        end
      end
    end

    def apply_frame_locks_and_toggles
      # NoClip
      if @toggles["noClip"]
        $game_player.through = true
      end
      # System flags
      if defined?($game_system) && $game_system
        if @toggles["noEncounter"] || !@toggles["encounterEnabled"]
          $game_system.encounter_disabled = true
        end
        $game_system.menu_disabled = !@toggles["menuEnabled"] if !@toggles["menuEnabled"]
        $game_system.save_disabled = !@toggles["saveEnabled"] if !@toggles["saveEnabled"]
        $game_system.formation_disabled = !@toggles["formationEnabled"] if !@toggles["formationEnabled"]
      end
      # Gold lock
      if !@locks["gold"].nil?
        target_g = @locks["gold"].to_i
        diff = target_g - $game_party.gold
        $game_party.gain_gold(diff) if diff != 0
      end
      # Switch locks
      if defined?($game_switches) && $game_switches && !@locks["switches"].empty?
        @locks["switches"].each do |k, v|
          id = k.to_i
          $game_switches[id] = !!v if id >= 1 && $game_switches[id] != !!v
        end
      end
      # Variable locks
      if defined?($game_variables) && $game_variables && !@locks["variables"].empty?
        @locks["variables"].each do |k, v|
          id = k.to_i
          $game_variables[id] = v if id >= 1 && $game_variables[id] != v
        end
      end
      # Party HP/MP/TP God locks
      if @toggles["godMode"] || @toggles["hpLock"] || @toggles["mpLock"] || @toggles["tpLock"]
        $game_party.members.each do |a|
          next unless a
          if @toggles["godMode"] || @toggles["hpLock"]
            val = (@toggles["godMode"] || @toggles["hpLockMax"]) ? a.mhp : @toggles["hpLockVal"].to_i
            a.hp = clamp_val(val, 1, a.mhp) if a.hp != val
          end
          if @toggles["mpLock"]
            val = @toggles["mpLockMax"] ? a.mmp : @toggles["mpLockVal"].to_i
            a.mp = clamp_val(val, 0, a.mmp) if a.mp != val
          end
          if @toggles["tpLock"]
            val = @toggles["tpLockMax"] ? 100 : @toggles["tpLockVal"].to_i
            a.tp = clamp_val(val, 0, 100) if a.tp != val
          end
        end
      end
    end

    def ensure_ipc_dir
      begin
        Dir.mkdir(".saku") unless File.directory?(".saku")
        Dir.mkdir(IPC_DIR) unless File.directory?(IPC_DIR)
      rescue Exception
      end
    end

    def build_actors_snapshot
      return [] unless game_ready? && defined?($data_actors) && $data_actors && defined?($game_actors) && $game_actors
      party_ids = {}
      $game_party.members.each { |m| party_ids[m.id] = true if m }
      out = []
      $data_actors.each_with_index do |da, idx|
        next unless da && idx >= 1
        a = $game_actors[idx]
        next unless a
        out << {
          "id" => a.id,
          "name" => a.name.to_s,
          "level" => a.level.to_i,
          "hp" => a.hp.to_i,
          "mhp" => a.mhp.to_i,
          "mp" => a.mp.to_i,
          "mmp" => a.mmp.to_i,
          "tp" => a.tp.to_i,
          "atk" => a.atk.to_i,
          "def" => a.def.to_i,
          "mat" => a.mat.to_i,
          "mdf" => a.mdf.to_i,
          "agi" => a.agi.to_i,
          "luk" => a.luk.to_i,
          "exp" => a.exp.to_i,
          "in_party" => !!party_ids[a.id]
        }
        break if out.size >= 40
      end
      out
    rescue Exception
      []
    end

    def write_state_file
      ensure_ipc_dir
      ready = game_ready?
      payload = {
        "token" => SAKU_TOKEN,
        "ready" => ready,
        "left_ctrl_held" => @left_ctrl_held,
        "active_speed" => @active_speed,
        "in_battle" => (ready ? !!$game_party.in_battle : false),
        "gold" => (ready ? $game_party.gold.to_i : 0),
        "map_id" => (ready ? $game_map.map_id.to_i : 0),
        "map_name" => current_map_name,
        "player_x" => (ready ? $game_player.x.to_i : 0),
        "player_y" => (ready ? $game_player.y.to_i : 0),
        "scene_name" => current_scene_name,
        "actors" => build_actors_snapshot,
        "locks" => @locks,
        "toggles" => @toggles,
        "trans_enabled" => @trans_enabled,
        "trans_count" => @trans_count,
        "query_result" => @pending_query_result,
        "ack_toast" => @pending_toast
      }
      @pending_query_result = nil
      @pending_toast = ""
      json_str = MiniJson.encode(payload)
      begin
        File.open(STATE_TMP, "wb") { |f| f.write(json_str) }
        File.rename(STATE_TMP, STATE_PATH)
      rescue Exception
        begin
          File.open(STATE_PATH, "wb") { |f| f.write(json_str) }
        rescue Exception
        end
      end
    end

    def poll_commands_file
      return false unless File.exist?(CMD_PATH)
      raw = nil
      begin
        raw = File.open(CMD_PATH, "rb:UTF-8") { |f| f.read }
      rescue Exception
        return false
      end
      return false if !raw || raw.empty?
      parsed = MiniJson.decode(raw)
      return false unless parsed.is_a?(Hash)
      seq = parsed["seq"].to_i
      return false if seq <= @last_cmd_seq
      @last_cmd_seq = seq
      cmds = parsed["commands"]
      return false unless cmds.is_a?(Array) && !cmds.empty?
      cmds.each do |cmd|
        next unless cmd.is_a?(Hash)
        begin
          execute_command(cmd)
        rescue Exception => e
          @pending_toast = "指令异常: #{e.message}"
        end
      end
      true
    end

    # --------------------------------------------------------------------------
    # Command Dispatcher (100% compatible with CheatWindow.vue)
    # --------------------------------------------------------------------------
    def execute_command(cmd)
      type = cmd["type"].to_s
      case type
      when "setToggle"
        key = cmd["key"].to_s
        val = cmd["value"]
        if @toggles.key?(key)
          @toggles[key] = val
          if game_ready?
            case key
            when "noClip"
              $game_player.through = !!val
            when "noEncounter"
              $game_system.encounter_disabled = !!val if $game_system
              @toggles["encounterEnabled"] = !val
            when "encounterEnabled"
              $game_system.encounter_disabled = !val if $game_system
              @toggles["noEncounter"] = !val
            when "menuEnabled"
              $game_system.menu_disabled = !val if $game_system
            when "saveEnabled"
              $game_system.save_disabled = !val if $game_system
            when "formationEnabled"
              $game_system.formation_disabled = !val if $game_system
            when "showFollowers"
              $game_player.followers.visible = !!val if $game_player.respond_to?(:followers) && $game_player.followers
            end
          end
        end

      when "setGold"
        return unless game_ready?
        target = [cmd["value"].to_i, 0].max
        $game_party.gain_gold(target - $game_party.gold)
        @pending_toast = "金钱已设为 #{target}"

      when "addGold"
        return unless game_ready?
        delta = cmd["delta"].to_i
        $game_party.gain_gold(delta)
        @pending_toast = "金钱 #{delta >= 0 ? '+' : ''}#{delta}"

      when "setLock"
        kind = cmd["kind"].to_s
        enabled = !!cmd["enabled"]
        if kind == "gold"
          @locks["gold"] = enabled ? cmd["value"].to_i : nil
        elsif kind == "switch"
          id = cmd["id"].to_s
          if enabled
            @locks["switches"][id] = !!cmd["value"]
          else
            @locks["switches"].delete(id)
          end
        elsif kind == "variable"
          id = cmd["id"].to_s
          if enabled
            @locks["variables"][id] = cmd["value"].to_i
          else
            @locks["variables"].delete(id)
          end
        end

      when "clearAllLocks"
        @locks = { "gold" => nil, "switches" => {}, "variables" => {} }
        @pending_toast = "已清空全部数据锁定"

      when "pushScene"
        return unless game_ready?
        name = cmd["scene"].to_s
        klass = case name
                when "Scene_Menu" then (defined?(Scene_Menu) ? Scene_Menu : nil)
                when "Scene_Save" then (defined?(Scene_Save) ? Scene_Save : nil)
                when "Scene_Load" then (defined?(Scene_Load) ? Scene_Load : nil)
                when "Scene_Item" then (defined?(Scene_Item) ? Scene_Item : nil)
                when "Scene_Skill" then (defined?(Scene_Skill) ? Scene_Skill : nil)
                when "Scene_Equip" then (defined?(Scene_Equip) ? Scene_Equip : nil)
                when "Scene_Status" then (defined?(Scene_Status) ? Scene_Status : nil)
                when "Scene_Name" then (defined?(Scene_Name) ? Scene_Name : nil)
                when "Scene_Title" then (defined?(Scene_Title) ? Scene_Title : nil)
                when "Scene_Map" then (defined?(Scene_Map) ? Scene_Map : nil)
                when "Scene_Gameover" then (defined?(Scene_Gameover) ? Scene_Gameover : nil)
                else nil
                end
        if klass
          SceneManager.call(klass)
          @pending_toast = "已打开 #{name}"
        else
          @pending_toast = "VX Ace 不支持场景 #{name}"
        end

      when "clearPictures"
        return unless game_ready?
        $game_map.screen.clear_pictures if $game_map.screen.respond_to?(:clear_pictures)
        @pending_toast = "已清除全部图片"

      when "clearCurrentEvent"
        return unless game_ready?
        $game_map.interpreter.clear if $game_map.interpreter.respond_to?(:clear)
        @pending_toast = "已强制中止当前事件"

      when "clearMoveRoute"
        return unless game_ready?
        $game_player.instance_variable_set(:@move_route_forcing, false)
        @pending_toast = "已解除强制移动路径"

      when "closeAllWindows"
        return unless game_ready?
        $game_message.clear if defined?($game_message) && $game_message
        @pending_toast = "已清空对话框"

      when "gotoTitle"
        SceneManager.goto(Scene_Title) if defined?(Scene_Title)
        @pending_toast = "已返回标题画面"

      when "gotoMap"
        SceneManager.goto(Scene_Map) if defined?(Scene_Map)
        @pending_toast = "已返回地图"

      when "fadeInScreen"
        return unless game_ready?
        $game_map.screen.start_fadein(10) if $game_map.screen.respond_to?(:start_fadein)
        @pending_toast = "已强制淡入画面"

      when "fixErrorFreeze"
        return unless game_ready?
        $game_map.interpreter.clear if $game_map.interpreter.respond_to?(:clear)
        $game_player.instance_variable_set(:@move_route_forcing, false)
        $game_message.clear if defined?($game_message) && $game_message
        $game_map.screen.start_fadein(1) if $game_map.screen.respond_to?(:start_fadein)
        @pending_toast = "已执行防卡死恢复"

      when "forceSave"
        return unless game_ready?
        if defined?(Scene_Save)
          SceneManager.call(Scene_Save)
          @pending_toast = "已打开强制存档界面"
        end

      when "healAll"
        return unless game_ready?
        $game_party.members.each { |a| a.recover_all if a }
        @pending_toast = "全队已完全恢复"

      when "winBattle"
        if game_ready? && $game_party.in_battle && defined?(BattleManager)
          $game_troop.members.each { |e| e.hp = 0 if e && e.alive? }
          BattleManager.process_victory if BattleManager.respond_to?(:process_victory)
          @pending_toast = "已强制战斗胜利"
        end

      when "escapeBattle"
        if game_ready? && $game_party.in_battle && defined?(BattleManager)
          BattleManager.process_abort if BattleManager.respond_to?(:process_abort)
          @pending_toast = "已强制脱离战斗"
        end

      when "enemiesHp1"
        if game_ready? && $game_party.in_battle
          $game_troop.members.each { |e| e.hp = 1 if e && e.alive? }
          @pending_toast = "敌方全体 HP 已置为 1"
        end

      when "enemiesHpMax"
        if game_ready? && $game_party.in_battle
          $game_troop.members.each { |e| e.hp = e.mhp if e }
          @pending_toast = "敌方全体 HP 已回满"
        end

      when "partyHp1"
        return unless game_ready?
        $game_party.members.each { |a| a.hp = 1 if a }
        @pending_toast = "我方全体 HP 已置为 1"

      when "partyHp0", "loseBattle"
        if game_ready?
          $game_party.members.each { |a| a.hp = 0 if a }
          BattleManager.process_defeat if $game_party.in_battle && defined?(BattleManager) && BattleManager.respond_to?(:process_defeat)
          @pending_toast = "已触发战败/全员倒下"
        end

      when "setActorLevel"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        if a
          lv = clamp_val(cmd["value"].to_i, 1, a.max_level)
          a.change_level(lv, false)
          @pending_toast = "#{a.name} 等级 → #{lv}"
        end

      when "maxActorLevel"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        if a
          a.change_level(a.max_level, false)
          @pending_toast = "#{a.name} 已满级"
        end

      when "setActorExp"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        if a
          exp = [cmd["value"].to_i, 0].max
          a.change_exp(exp, false)
          @pending_toast = "#{a.name} EXP → #{exp}"
        end

      when "healActor"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        if a
          a.recover_all
          @pending_toast = "#{a.name} 已完全恢复"
        end

      when "clearActorStates"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        if a
          a.clear_states
          @pending_toast = "#{a.name} 状态已清除"
        end

      when "learnAllSkills"
        return unless game_ready? && defined?($data_skills)
        a = $game_actors[cmd["actorId"].to_i]
        if a
          $data_skills.each_with_index do |sk, sid|
            next unless sk && sid >= 1 && !sk.name.to_s.empty?
            a.learn_skill(sid)
          end
          @pending_toast = "#{a.name} 已习得全部技能"
        end

      when "addActorParam"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        pid = cmd["paramIndex"].to_i
        delta = cmd["delta"].to_i
        if a && pid >= 0 && pid <= 7
          a.add_param(pid, delta)
          @pending_toast = "#{a.name} 属性 ##{pid} #{delta >= 0 ? '+' : ''}#{delta}"
        end

      when "setActorParam"
        return unless game_ready?
        a = $game_actors[cmd["actorId"].to_i]
        pid = cmd["paramIndex"].to_i
        val = cmd["value"].to_i
        if a && pid >= 0 && pid <= 7
          cur = a.param(pid)
          a.add_param(pid, val - cur)
          @pending_toast = "#{a.name} 属性 ##{pid} → #{val}"
        end

      when "togglePartyMember"
        return unless game_ready?
        aid = cmd["actorId"].to_i
        if cmd["inParty"]
          $game_party.add_actor(aid)
        else
          $game_party.remove_actor(aid)
        end
        @pending_toast = "已调整队员 ##{aid}"

      when "queryItems"
        handle_query_items(cmd)

      when "gainItem"
        return unless game_ready?
        obj = resolve_item_obj(cmd["subTab"].to_s, cmd["id"].to_i)
        if obj
          delta = cmd["delta"].to_i
          $game_party.gain_item(obj, delta)
          @pending_toast = "#{obj.name} #{delta >= 0 ? '+' : ''}#{delta}"
        end

      when "setItemCount"
        return unless game_ready?
        obj = resolve_item_obj(cmd["subTab"].to_s, cmd["id"].to_i)
        if obj
          target = [cmd["value"].to_i, 0].max
          cur = $game_party.item_number(obj)
          $game_party.gain_item(obj, target - cur)
          @pending_toast = "#{obj.name} 数量 → #{target}"
        end

      when "gainAllFilteredItems"
        return unless game_ready?
        sub = cmd["subTab"].to_s
        delta = cmd["delta"].to_i
        q = cmd["query"].to_s.downcase
        arr = item_table_for(sub)
        cnt = 0
        arr.each_with_index do |it, id|
          next unless it && id >= 1 && !it.name.to_s.empty?
          next if !q.empty? && !it.name.to_s.downcase.include?(q) && !id.to_s.include?(q)
          $game_party.gain_item(it, delta)
          cnt += 1
        end
        @pending_toast = "已批量增减 #{cnt} 项"

      when "queryFlags"
        handle_query_flags(cmd)

      when "setSwitch"
        return unless game_ready?
        id = cmd["id"].to_i
        val = !!cmd["value"]
        if id >= 1
          $game_switches[id] = val
          @pending_toast = "开关 ##{id} → #{val ? 'ON' : 'OFF'}"
        end

      when "setVariable"
        return unless game_ready?
        id = cmd["id"].to_i
        val = cmd["value"].to_i
        if id >= 1
          $game_variables[id] = val
          @pending_toast = "变量 ##{id} → #{val}"
        end

      when "queryMinimap"
        handle_query_minimap(cmd)

      when "queryEventDetail"
        handle_query_event_detail(cmd)

      when "setSelfSwitch"
        return unless game_ready?
        mid = cmd["mapId"].to_i
        mid = $game_map.map_id if mid <= 0
        eid = cmd["eventId"].to_i
        k = cmd["key"].to_s
        if eid >= 1 && ["A", "B", "C", "D"].include?(k)
          $game_self_switches[[mid, eid, k]] = !!cmd["value"]
          @pending_toast = "事件 ##{eid} 独立开关 #{k} → #{cmd['value'] ? 'ON' : 'OFF'}"
        end

      when "toggleAllSelfSwitches"
        return unless game_ready?
        mid = cmd["mapId"].to_i
        mid = $game_map.map_id if mid <= 0
        eid = cmd["eventId"].to_i
        if eid >= 1
          ["A", "B", "C", "D"].each do |k|
            $game_self_switches[[mid, eid, k]] = !$game_self_switches[[mid, eid, k]]
          end
          @pending_toast = "已切换事件 ##{eid} 全部独立开关"
        end

      when "startMapEvent"
        return unless game_ready?
        eid = cmd["eventId"].to_i
        ev = $game_map.events[eid]
        if ev
          ev.start
          @pending_toast = "已触发地图事件 ##{eid}"
        end

      when "runEventPageFrom"
        return unless game_ready?
        eid = cmd["eventId"].to_i
        pidx = cmd["pageIndex"].to_i
        cidx = cmd["cmdIndex"].to_i
        ev = $game_map.events[eid]
        ed = ev ? ev.instance_variable_get(:@event) : nil
        page = (ed && ed.pages && ed.pages[pidx]) ? ed.pages[pidx] : nil
        if page && page.list && cidx >= 0 && cidx < page.list.size
          sub_list = page.list[cidx..-1]
          $game_map.interpreter.setup(sub_list, eid)
          @pending_toast = "已从第 #{cidx + 1} 行执行事件 ##{eid}"
        end

      when "queryMaps"
        handle_query_maps(cmd)

      when "teleport"
        return unless game_ready?
        mid = cmd["mapId"].to_i
        mid = $game_map.map_id if mid <= 0
        tx = cmd["x"].to_i
        ty = cmd["y"].to_i
        $game_player.reserve_transfer(mid, tx, ty, $game_player.direction)
        @pending_toast = "传送至地图 ##{mid} (#{tx}, #{ty})"

      when "queryCommonEvents"
        handle_query_common_events(cmd)

      when "runCommonEvent"
        return unless game_ready?
        cid = cmd["id"].to_i
        if cid >= 1
          $game_temp.reserve_common_event(cid)
          @pending_toast = "已触发公共事件 ##{cid}"
        end

      when "setTransEnabled"
        @trans_enabled = !!cmd["enabled"]
        @pending_toast = @trans_enabled ? "已开启游戏内实时翻译" : "已暂停实时翻译（显示原文）"

      when "reloadTranslations"
        load_translations_tsv
        @pending_toast = "已热重载译文词典（#{@trans_count} 条）"

      when "inspectEvent"
        handle_inspect_event(cmd)

      when "evalJs"
        code = cmd["code"].to_s
        begin
          res = eval(code, TOPLEVEL_BINDING)
          @pending_query_result = {
            "req_id" => cmd["reqId"].to_i,
            "kind" => "eval",
            "sub_tab" => "debug",
            "total" => 1,
            "rows" => [{ "ok" => true, "output" => res.inspect.to_s[0, 2000] }]
          }
        rescue Exception => e
          @pending_query_result = {
            "req_id" => cmd["reqId"].to_i,
            "kind" => "eval",
            "sub_tab" => "debug",
            "total" => 1,
            "rows" => [{ "ok" => false, "output" => "#{e.class}: #{e.message}" }]
          }
        end
      end
    end

    def item_table_for(sub)
      case sub
      when "weapons" then (defined?($data_weapons) && $data_weapons ? $data_weapons : [])
      when "armors" then (defined?($data_armors) && $data_armors ? $data_armors : [])
      else (defined?($data_items) && $data_items ? $data_items : [])
      end
    end

    def resolve_item_obj(sub, id)
      return nil if id < 1
      item_table_for(sub)[id]
    end

    def handle_query_items(cmd)
      sub = cmd["subTab"].to_s
      q = cmd["query"].to_s.downcase
      owned_only = !!cmd["ownedOnly"]
      rows = []
      if game_ready?
        item_table_for(sub).each_with_index do |it, id|
          next unless it && id >= 1
          nm = it.name.to_s
          next if nm.empty?
          cnt = $game_party.item_number(it).to_i
          next if owned_only && cnt <= 0
          next if !q.empty? && !nm.downcase.include?(q) && !id.to_s.include?(q)
          rows << {
            "id" => id,
            "name" => nm,
            "count" => cnt,
            "description" => it.description.to_s[0, 120],
            "icon_index" => it.icon_index.to_i
          }
          break if rows.size >= 300
        end
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "items",
        "sub_tab" => sub,
        "total" => rows.size,
        "rows" => rows
      }
    end

    def handle_query_flags(cmd)
      sub = cmd["subTab"].to_s
      q = cmd["query"].to_s.downcase
      non_empty_only = !!cmd["nonEmptyOnly"]
      rows = []
      if game_ready? && defined?($data_system) && $data_system
        if sub == "variables"
          names = $data_system.variables || []
          (1...names.size).each do |id|
            nm = names[id].to_s
            val = $game_variables[id]
            next if non_empty_only && nm.empty? && (val == 0 || val.nil?)
            next if !q.empty? && !nm.downcase.include?(q) && !id.to_s.include?(q)
            rows << {
              "id" => id,
              "name" => nm,
              "value" => val.is_a?(Numeric) ? val : val.to_s,
              "locked" => @locks["variables"].key?(id.to_s)
            }
            break if rows.size >= 300
          end
        else
          names = $data_system.switches || []
          (1...names.size).each do |id|
            nm = names[id].to_s
            val = !!$game_switches[id]
            next if non_empty_only && nm.empty? && !val
            next if !q.empty? && !nm.downcase.include?(q) && !id.to_s.include?(q)
            rows << {
              "id" => id,
              "name" => nm,
              "value" => val,
              "locked" => @locks["switches"].key?(id.to_s)
            }
            break if rows.size >= 300
          end
        end
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "flags",
        "sub_tab" => sub,
        "total" => rows.size,
        "rows" => rows
      }
    end

    def handle_query_minimap(cmd)
      if !game_ready?
        @pending_query_result = { "req_id" => cmd["reqId"].to_i, "kind" => "minimap", "sub_tab" => "minimap", "total" => 0, "rows" => [] }
        return
      end
      mw = $game_map.width.to_i
      mh = $game_map.height.to_i
      mid = $game_map.map_id.to_i
      grid = ""
      if mw > 0 && mh > 0 && mw * mh <= 62500
        chars = []
        (0...mh).each do |gy|
          (0...mw).each do |gx|
            mask = 0
            mask |= 1 if $game_map.passable?(gx, gy, 2)
            mask |= 2 if $game_map.passable?(gx, gy, 4)
            mask |= 4 if $game_map.passable?(gx, gy, 6)
            mask |= 8 if $game_map.passable?(gx, gy, 8)
            chars << mask.to_s(16)
          end
        end
        grid = chars.join("")
      end
      evs = []
      $game_map.events.values.each do |ev|
        next unless ev
        eid = ev.id.to_i
        ed = ev.instance_variable_get(:@event)
        page = ev.instance_variable_get(:@page)
        has_tp = false
        scan_pages = page ? [page] : (ed && ed.pages ? ed.pages : [])
        scan_pages.each do |sp|
          next unless sp && sp.list
          sp.list.each do |c|
            if c && c.code == 201
              has_tp = true
              break
            end
          end
          break if has_tp
        end
        evs << {
          "id" => eid,
          "name" => (ed && !ed.name.to_s.empty? ? ed.name.to_s : "EV#{eid}"),
          "note" => "",
          "x" => ev.x.to_i,
          "y" => ev.y.to_i,
          "erased" => !!ev.instance_variable_get(:@erased),
          "has_page" => !page.nil?,
          "trigger" => (page ? page.trigger.to_i : -1),
          "has_transfer" => has_tp,
          "self_switches" => {
            "A" => !!$game_self_switches[[mid, eid, "A"]],
            "B" => !!$game_self_switches[[mid, eid, "B"]],
            "C" => !!$game_self_switches[[mid, eid, "C"]],
            "D" => !!$game_self_switches[[mid, eid, "D"]]
          }
        }
        break if evs.size >= 500
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "minimap",
        "sub_tab" => "minimap",
        "total" => evs.size,
        "rows" => [{
          "map_id" => mid,
          "map_name" => current_map_name,
          "width" => mw,
          "height" => mh,
          "grid" => grid,
          "events" => evs
        }]
      }
    end

    def handle_query_event_detail(cmd)
      eid = cmd["eventId"].to_i
      ev = game_ready? ? $game_map.events[eid] : nil
      ed = ev ? ev.instance_variable_get(:@event) : nil
      if !ev || !ed
        @pending_query_result = { "req_id" => cmd["reqId"].to_i, "kind" => "eventDetail", "sub_tab" => "minimap", "total" => 0, "rows" => [] }
        return
      end
      mid = $game_map.map_id.to_i
      active_page = ev.instance_variable_get(:@page)
      sw_names = (defined?($data_system) && $data_system && $data_system.switches) ? $data_system.switches : []
      var_names = (defined?($data_system) && $data_system && $data_system.variables) ? $data_system.variables : []
      pages_out = []
      (ed.pages || []).each_with_index do |pg, pi|
        cond = pg.condition
        conds = []
        if cond
          if cond.switch1_valid
            sid = cond.switch1_id.to_i
            conds << { "kind" => "switch", "id" => sid, "label" => "开关 ##{sid} #{sw_names[sid]}", "active" => !!$game_switches[sid] }
          end
          if cond.switch2_valid
            sid = cond.switch2_id.to_i
            conds << { "kind" => "switch", "id" => sid, "label" => "开关 ##{sid} #{sw_names[sid]}", "active" => !!$game_switches[sid] }
          end
          if cond.variable_valid
            vid = cond.variable_id.to_i
            conds << { "kind" => "variable", "id" => vid, "label" => "变量 ##{vid} #{var_names[vid]} >= #{cond.variable_value}", "active" => ($game_variables[vid].to_i >= cond.variable_value.to_i) }
          end
          if cond.self_switch_valid
            sk = cond.self_switch_ch.to_s
            conds << { "kind" => "self_switch", "key" => sk, "label" => "独立开关 #{sk}", "active" => !!$game_self_switches[[mid, eid, sk]] }
          end
        end
        cmds_out = []
        (pg.list || []).each_with_index do |c, ci|
          next unless c
          code = c.code.to_i
          ps = c.parameters || []
          detail = ""
          tp = nil
          if code == 401 || code == 108 || code == 408 || code == 355 || code == 655
            detail = ps[0].to_s
          elsif code == 121
            detail = "##{ps[0]}~#{ps[1]} = #{ps[2] == 0 ? 'ON' : 'OFF'}"
          elsif code == 122
            detail = "变量 ##{ps[0]}~#{ps[1]} op=#{ps[2]}"
          elsif code == 123
            detail = "独立开关 #{ps[0]} = #{ps[1] == 0 ? 'ON' : 'OFF'}"
          elsif code == 117
            detail = "公共事件 ##{ps[0]}"
          elsif code == 201 && ps[0] == 0
            detail = "TP: #{ps[1]}, x:#{ps[2]}, y:#{ps[3]}"
            tp = { "map_id" => ps[1].to_i, "x" => ps[2].to_i, "y" => ps[3].to_i }
          else
            detail = ps.map { |x| x.to_s }.join(", ")[0, 120]
          end
          cmds_out << {
            "index" => ci,
            "code" => code,
            "indent" => c.indent.to_i,
            "name" => CMD_NAMES[code] || "指令 #{code}",
            "detail" => detail,
            "tp" => tp
          }
          break if cmds_out.size >= 400
        end
        pages_out << {
          "index" => pi,
          "active" => (pg == active_page),
          "trigger" => pg.trigger.to_i,
          "command_count" => (pg.list ? pg.list.size : 0),
          "conditions" => conds,
          "commands" => cmds_out
        }
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "eventDetail",
        "sub_tab" => "minimap",
        "total" => pages_out.size,
        "rows" => [{
          "map_id" => mid,
          "event_id" => eid,
          "name" => (ed.name.to_s.empty? ? "EV#{eid}" : ed.name.to_s),
          "x" => ev.x.to_i,
          "y" => ev.y.to_i,
          "erased" => !!ev.instance_variable_get(:@erased),
          "self_switches" => {
            "A" => !!$game_self_switches[[mid, eid, "A"]],
            "B" => !!$game_self_switches[[mid, eid, "B"]],
            "C" => !!$game_self_switches[[mid, eid, "C"]],
            "D" => !!$game_self_switches[[mid, eid, "D"]]
          },
          "pages" => pages_out
        }]
      }
    end

    def handle_query_maps(cmd)
      q = cmd["query"].to_s.downcase
      rows = []
      if defined?($data_mapinfos) && $data_mapinfos
        $data_mapinfos.keys.sort.each do |id|
          info = $data_mapinfos[id]
          next unless info
          nm = info.name.to_s
          next if !q.empty? && !nm.downcase.include?(q) && !id.to_s.include?(q)
          rows << { "id" => id.to_i, "name" => nm }
          break if rows.size >= 500
        end
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "maps",
        "sub_tab" => "maps",
        "total" => rows.size,
        "rows" => rows
      }
    end

    def handle_query_common_events(cmd)
      q = cmd["query"].to_s.downcase
      rows = []
      if defined?($data_common_events) && $data_common_events
        $data_common_events.each_with_index do |ce, id|
          next unless ce && id >= 1
          nm = ce.name.to_s
          next if nm.empty? && q.empty?
          next if !q.empty? && !nm.downcase.include?(q) && !id.to_s.include?(q)
          rows << { "id" => id, "name" => nm, "trigger" => ce.trigger.to_i }
          break if rows.size >= 400
        end
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "commonEvents",
        "sub_tab" => "commonEvents",
        "total" => rows.size,
        "rows" => rows
      }
    end

    def handle_inspect_event(cmd)
      info = "当前无运行中事件"
      if game_ready?
        interp = $game_map.interpreter
        if interp && interp.running?
          eid = interp.instance_variable_get(:@event_id).to_i
          idx = interp.instance_variable_get(:@index).to_i
          info = "地图 ##{$game_map.map_id} 正在运行事件 ##{eid}（指令索引 #{idx}）"
        end
      end
      @pending_query_result = {
        "req_id" => cmd["reqId"].to_i,
        "kind" => "inspectEvent",
        "sub_tab" => "debug",
        "total" => 1,
        "rows" => [{ "summary" => info }]
      }
    end
  end
end

# ==============================================================================
# RGSS3 Hooks (safe-wrapped so SakuCheat never crashes the game)
# ==============================================================================

begin
  class << Graphics
    unless method_defined?(:saku_orig_update)
      alias_method :saku_orig_update, :update
      def update
        saku_orig_update
        SakuCheat.update_frame
      end
    end
  end
rescue Exception
end

begin
  class Game_Player
    unless method_defined?(:saku_orig_real_move_speed)
      alias_method :saku_orig_real_move_speed, :real_move_speed
      def real_move_speed
        base = saku_orig_real_move_speed
        add = SakuCheat.toggles ? SakuCheat.toggles["moveSpeedAdd"].to_f : 0.0
        add += 1.0 if SakuCheat.toggles && SakuCheat.toggles["fastMove"]
        base + add
      rescue Exception
        saku_orig_real_move_speed
      end
    end
    if method_defined?(:dash?) && !method_defined?(:saku_orig_dash?)
      alias_method :saku_orig_dash?, :dash?
      def dash?
        return true if SakuCheat.toggles && SakuCheat.toggles["alwaysDash"]
        saku_orig_dash?
      rescue Exception
        saku_orig_dash?
      end
    end
  end
rescue Exception
end

begin
  class Game_Actor
    if method_defined?(:gain_exp) && !method_defined?(:saku_orig_gain_exp)
      alias_method :saku_orig_gain_exp, :gain_exp
      def gain_exp(exp)
        rate = SakuCheat.toggles ? SakuCheat.toggles["expRate"].to_f : 1.0
        exp = (exp * rate).to_i if exp > 0 && rate > 0 && rate != 1.0
        saku_orig_gain_exp(exp)
      rescue Exception
        saku_orig_gain_exp(exp)
      end
    end
  end
rescue Exception
end

begin
  class Game_Battler
    if method_defined?(:make_damage_value) && !method_defined?(:saku_orig_make_damage_value)
      alias_method :saku_orig_make_damage_value, :make_damage_value
      def make_damage_value(user, item)
        saku_orig_make_damage_value(user, item)
        if SakuCheat.toggles
          if SakuCheat.toggles["oneHitKill"] && self.is_a?(Game_Enemy) && user.is_a?(Game_Actor)
            @result.hp_damage = 999999 if @result && @result.hp_damage >= 0
          elsif SakuCheat.toggles["godMode"] && self.is_a?(Game_Actor)
            @result.hp_damage = 0 if @result && @result.hp_damage > 0
          end
        end
      rescue Exception
      end
    end
  end
rescue Exception
end

begin
  class Game_Message
    if method_defined?(:add) && !method_defined?(:saku_orig_add)
      alias_method :saku_orig_add, :add
      def add(text)
        saku_orig_add(SakuCheat.translate_text(text))
      rescue Exception
        saku_orig_add(text)
      end
    end
  end
rescue Exception
end

begin
  class Window_Base
    if method_defined?(:convert_escape_characters) && !method_defined?(:saku_orig_convert_escape_characters)
      alias_method :saku_orig_convert_escape_characters, :convert_escape_characters
      def convert_escape_characters(text)
        saku_orig_convert_escape_characters(SakuCheat.translate_text(text))
      rescue Exception
        saku_orig_convert_escape_characters(text)
      end
    end
  end
rescue Exception
end

begin
  class Bitmap
    if method_defined?(:draw_text) && !method_defined?(:saku_orig_draw_text)
      alias_method :saku_orig_draw_text, :draw_text
      def draw_text(*args)
        if !SakuCheat.in_draw_text && SakuCheat.trans_enabled && SakuCheat.trans_count > 0
          SakuCheat.in_draw_text = true
          begin
            if args.size >= 2 && args[1].is_a?(String)
              args[1] = SakuCheat.translate_text(args[1])
            elsif args.size >= 5 && args[4].is_a?(String)
              args[4] = SakuCheat.translate_text(args[4])
            end
          ensure
            SakuCheat.in_draw_text = false
          end
        end
        saku_orig_draw_text(*args)
      rescue Exception
        SakuCheat.in_draw_text = false
        saku_orig_draw_text(*args)
      end
    end
  end
rescue Exception
end

SakuCheat.init
