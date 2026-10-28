package config

import (
	"fmt"
	"os"
	"strings"
)

// Config holds all runtime configuration sourced from the environment.
type Config struct {
	Port         string
	DatabaseURL  string
	KafkaBrokers []string
	JWKSURL      string
	JWTIssuer    string
	WebOrigin    string
	LogLevel     string

	// FCMServiceAccount is the Firebase service-account key (raw JSON or base64
	// JSON) used to send mobile push. Optional: unset disables push and leaves the
	// rest of the service untouched. FCMServiceAccountFile is the same key read
	// from a mounted file, for deployments that prefer a secret mount to an env var.
	FCMServiceAccount     string
	FCMServiceAccountFile string
}

// Load reads configuration from environment variables, applying sensible
// defaults that match docker-compose / .env.example.
func Load() (*Config, error) {
	cfg := &Config{
		// Fixed in-container port; compose maps ${NOTIFICATION_PORT}:8003 and the
		// healthcheck targets 8003 inside the container.
		Port:        "8003",
		DatabaseURL: os.Getenv("NOTIFICATION_DATABASE_URL"),
		JWKSURL:     os.Getenv("JWKS_URL"),
		JWTIssuer:   getEnv("JWT_ISSUER", "task-board"),
		WebOrigin:   getEnv("WEB_ORIGIN", "http://localhost:5173"),
		LogLevel:    getEnv("LOG_LEVEL", "info"),

		FCMServiceAccount:     os.Getenv("FCM_SERVICE_ACCOUNT_JSON"),
		FCMServiceAccountFile: os.Getenv("FCM_SERVICE_ACCOUNT_FILE"),
	}

	brokers := getEnv("KAFKA_BROKERS", "kafka:9092")
	for _, b := range strings.Split(brokers, ",") {
		if b = strings.TrimSpace(b); b != "" {
			cfg.KafkaBrokers = append(cfg.KafkaBrokers, b)
		}
	}

	if cfg.DatabaseURL == "" {
		return nil, fmt.Errorf("NOTIFICATION_DATABASE_URL is required")
	}
	if cfg.JWKSURL == "" {
		return nil, fmt.Errorf("JWKS_URL is required")
	}
	if len(cfg.KafkaBrokers) == 0 {
		return nil, fmt.Errorf("KAFKA_BROKERS is required")
	}
	return cfg, nil
}

func getEnv(key, def string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return def
}
