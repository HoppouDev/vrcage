# Built-in configuration. $XDG_CONFIG_HOME/vrcage/*.hcl is merged over it in name order.

steam {
  # Used when Steam's environment names no install root.
  root = "${home}/.local/share/Steam"
  runtime_parts = [
    "ubuntu12_32",
    "ubuntu12_64",
    "steamrt32",
    "steamrt64",
    "legacycompat",
    "compatibilitytools.d",
  ]
}

network {
  blackhole = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "100.64.0.0/10",
    "169.254.0.0/16",
    "fc00::/7",
  ]
}

relay {
  osc_in      = 9000
  osc_out     = 9001
  max_proxies = 32
}

vr {
  wivrn  = "${runtime_dir}/wivrn/comp_ipc"
  monado = "${runtime_dir}/monado_comp_ipc"
}

timeouts {
  relay_connect = 30
  stop          = 5
  service_start = 10
}

defaults {
  vr           = false
  steamvr_ipc  = false
  steam_client = false
  # VRChat only.
  eac      = true
  proton   = null
  share    = []
  env      = {}
  pass_env = []

  gamescope {
    # null: the monitor's mode, fullscreen in desktop mode.
    width      = null
    height     = null
    refresh    = null
    fullscreen = null
    args       = []
  }
}

# VRChat
game "438100" {
  vr = true
}
