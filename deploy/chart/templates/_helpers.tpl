{{- define "quark.selector" -}}
app.kubernetes.io/name: quark
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end }}

{{- define "quark.security" -}}
runAsNonRoot: true
readOnlyRootFilesystem: true
allowPrivilegeEscalation: false
capabilities:
  drop: ["ALL"]
{{- end }}

{{- define "quark.port" -}}
{{- $port := last (splitList ":" .) | int -}}
{{- if or (lt $port 1024) (gt $port 65535) -}}
{{- fail "Set each listener port between 1024 and 65535." -}}
{{- end -}}
{{- $port -}}
{{- end }}

{{- define "quark.secret" -}}
{{- default "quark-setup" .Values.existingSecret -}}
{{- end }}
