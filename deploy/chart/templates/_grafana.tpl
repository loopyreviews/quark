{{/* Generated from quark_observe::grafana_env with the public URL supplied by Helm. */}}
{{- define "quark.grafanaEnv" -}}
- name: GF_SERVER_HTTP_ADDR
  value: 127.0.0.1
- name: GF_SERVER_SERVE_FROM_SUB_PATH
  value: 'true'
- name: GF_AUTH_PROXY_ENABLED
  value: 'true'
- name: GF_AUTH_PROXY_HEADER_NAME
  value: X-WEBAUTH-USER
- name: GF_AUTH_PROXY_HEADER_PROPERTY
  value: username
- name: GF_AUTH_PROXY_AUTO_SIGN_UP
  value: 'true'
- name: GF_AUTH_PROXY_SYNC_TTL
  value: '0'
- name: GF_AUTH_PROXY_HEADERS
  value: Role:X-WEBAUTH-ROLE
- name: GF_AUTH_PROXY_ENABLE_LOGIN_TOKEN
  value: 'false'
- name: GF_AUTH_DISABLE_LOGIN_FORM
  value: 'true'
- name: GF_AUTH_BASIC_ENABLED
  value: 'false'
- name: GF_AUTH_ANONYMOUS_ENABLED
  value: 'false'
- name: GF_SECURITY_ALLOW_EMBEDDING
  value: 'true'
- name: GF_USERS_DEFAULT_THEME
  value: light
- name: GF_DATAPROXY_SEND_USER_HEADER
  value: 'true'
- name: GF_ANALYTICS_REPORTING_ENABLED
  value: 'false'
- name: GF_ANALYTICS_CHECK_FOR_UPDATES
  value: 'false'
- name: GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES
  value: 'false'
- name: GF_PLUGINS_PREINSTALL_DISABLED
  value: 'true'
- name: GF_SERVER_ROOT_URL
  value: {{ printf "%s/grafana/" (trimAll "/" .Values.config.QUARK_BASE_URL) | quote }}
# Restrict auth proxy requests to the local server and avoid a password-based bootstrap user.
- {name: GF_AUTH_PROXY_WHITELIST, value: "127.0.0.1"}
- {name: GF_SECURITY_DISABLE_INITIAL_ADMIN_CREATION, value: "true"}
- {name: GF_USERS_AUTO_ASSIGN_ORG_ROLE, value: Viewer}
- {name: GF_USERS_ALLOW_SIGN_UP, value: "false"}
- {name: GF_LOG_MODE, value: console}
{{- end }}
