{{- define "quark.env" -}}
{{- $env := deepCopy .Values.config -}}
{{- $service := printf "http://quark.%s.svc.cluster.local" .Release.Namespace -}}
{{- $_ := set $env "QUARK_NAMESPACE" (default .Release.Namespace $env.QUARK_NAMESPACE) -}}
{{- $_ := set $env "QUARK_API_INTERNAL_URL" (default (printf "%s:8080" $service) $env.QUARK_API_INTERNAL_URL) -}}
{{- $_ := set $env "QUARK_GATEWAY_TUNNEL_TARGET" (default (printf "%s:8082" $service) $env.QUARK_GATEWAY_TUNNEL_TARGET) -}}
{{- if and .Values.nodePort.enabled .Values.nodePort.gatewayPorts -}}
{{- $_ := set $env "QUARK_GATEWAY_PORTS" .Values.nodePort.gatewayPorts -}}
{{- end -}}
{{- if .Values.prometheus.enabled -}}
{{- $_ := set $env "QUARK_PROMETHEUS_URL" (default "http://127.0.0.1:9090" $env.QUARK_PROMETHEUS_URL) -}}
{{- end -}}
{{- if .Values.grafana.enabled -}}
{{- /* The sidecar reaches the server over the pod's loopback: a pod's own Service address does not lead back to it on every cluster. */ -}}
{{- if not $env.QUARK_GRAFANA_URL -}}
{{- $_ := set $env "QUARK_GRAFANA_DATASOURCE_URL" (default (printf "http://127.0.0.1:%s" (include "quark.port" $env.QUARK_LISTEN)) $env.QUARK_GRAFANA_DATASOURCE_URL) -}}
{{- end -}}
{{- $_ := set $env "QUARK_GRAFANA_URL" (default "http://127.0.0.1:3000" $env.QUARK_GRAFANA_URL) -}}
{{- end -}}
{{- if and (eq $env.QUARK_CLUSTER "kubeconfig") (not (and .Values.kubeconfigSecret $env.QUARK_KUBECONFIG $env.QUARK_KUBE_CONTEXT)) -}}
{{- fail "Set kubeconfigSecret, QUARK_KUBECONFIG and QUARK_KUBE_CONTEXT for kubeconfig mode." -}}
{{- end -}}
{{- range $name, $value := $env }}
{{- if ne (toString $value) "" }}
- name: {{ $name }}
  value: {{ $value | quote }}
{{- end }}
{{- end }}
{{- with .Values.mail }}
{{- if .provider }}
{{- if eq .provider "ses" }}
{{- if not (and .ses.region .ses.accessKeyId) }}
{{- fail "Set mail.ses.region and mail.ses.accessKeyId for mail.provider=ses." }}
{{- end }}
- name: QUARK_MAIL_SES_REGION
  value: {{ .ses.region | quote }}
- name: QUARK_MAIL_SES_ACCESS_KEY_ID
  value: {{ .ses.accessKeyId | quote }}
- name: QUARK_MAIL_SES_PORT
  value: {{ .ses.port | quote }}
- name: QUARK_MAIL_SES_SECRET_ACCESS_KEY_FILE
  value: /etc/quark/mail/secret
{{- else }}
- name: QUARK_MAIL_SMTP_URL_FILE
  value: /etc/quark/mail/secret
{{- end }}
- name: QUARK_MAIL_FROM
  value: {{ .from | quote }}
{{- with .helo }}
- name: QUARK_MAIL_HELO
  value: {{ . | quote }}
{{- end }}
{{- end }}
{{- end }}
{{- range $key := list "master-key" "setup-token" "metrics-token" }}
- name: QUARK_{{ $key | upper | replace "-" "_" }}
  valueFrom:
    secretKeyRef:
      name: {{ include "quark.secret" $ }}
      key: {{ $key }}
{{- end }}
{{- end }}
