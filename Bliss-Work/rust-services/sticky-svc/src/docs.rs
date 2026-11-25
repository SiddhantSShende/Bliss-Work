//! `/openapi.json`, `/docs`, `/redoc`: served only outside production, as the legacy does
//! (`app/main.py`: `docs_url=None if _prod else "/docs"`, same for `redoc_url`/`openapi_url`). In production all
//! three are plain 404s (no route is registered).
//!
//! The OpenAPI document is hand-written to describe the same operations FastAPI generated for the legacy
//! service (operation ids, summaries, docstring descriptions, parameter bounds, the three DTO schemas, the
//! `HTTPValidationError` pair). It is INTENDED to be semantically equivalent; it was never diffed against a real
//! FastAPI `/openapi.json` (no legacy process may be run here), and JSON key order is serde_json's, not
//! pydantic's. NOT reproduced: `/docs/oauth2-redirect` (a static Swagger helper page, 404 here).
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Value, json};

pub const TITLE: &str = "sticky-svc";

const LIST_PINS_DESCRIPTION: &str = "Open pins for the caller \u{2014} the authoritative \"what should be stuck to my\ndesktop\" list.\n\nOPEN only: a closed pin is a task that was completed, ignored or left, and\nonly that closes one.\n\nBy default also PINNED only. That default is what keeps every client that\npredates the pin API correct: it treats every row as \"float this\", so an\nUNPINNED row must not be in its answer. A client that understands the pin\nstate asks with `includeUnpinned=true` and gets those rows too, each\ncarrying `pinState`, so it can tell \"the user took this off their desktop\"\nfrom \"this was never pinned\" \u{2014} and render the right control for either.\n\nOrdered oldest-first, deliberately: when more commitments are outstanding\nthan fit on screen, the ones that have been waiting longest are the ones to\nshow.";
const ACK_DESCRIPTION: &str = "Confirm this note actually reached the user's screen.\n\nThis is what closes the loop for sticky-relay: an OPEN pin with a NULL\n`last_delivered_at` is one the server has no evidence anyone ever saw, which\nis the only case worth nudging about. Without this the watchdog would keep\nre-nudging a note that has been sitting on the desktop all along.\n\nIdempotent, and scoped to the caller's own pins \u{2014} 204 whether or not a row\nmatched, because \"there is no such pin\" and \"it is already acknowledged\" are\nboth fine outcomes for the client and neither is worth an error path.";
const PIN_DESCRIPTION: &str =
    "Pin \u{2014} or RE-pin \u{2014} a task. Repeating it leaves it pinned.";
const UNPIN_DESCRIPTION: &str = "Unpin a task: its note leaves every one of the caller's devices.\n\nThis records the USER's choice and nothing else. It does not close the\ncommitment \u{2014} the task stays assigned and actionable, and PUT brings the note\nback at any time. Only a terminal task status closes a pin; the two are kept\napart on purpose (see app/transitions.py). Repeating it leaves it unpinned.";
const UNDELIVERED_DESCRIPTION: &str = "Open pins with no delivery confirmation, older than `older_than_s`, AND\ndue for a nudge under the backoff ladder.\n\n\u{2500}\u{2500} Why this CLAIMS the rows \u{2500}\u{2500}\nSee `services/sticky-svc/app/routes/internal.py` for the full text: `delivery_attempts` is incremented by the same\nstatement that returns the rows, and `next_eligible_at` is a claim condition so the counter stays in step with\nthe caller's backoff ladder.";
const READYZ_DESCRIPTION: &str = "Readiness probe: verify the critical dependency (Postgres) is reachable.\n\nReturns 200 when a `SELECT 1` succeeds, or 503 (canonical error envelope via\nthe HTTPException handler) when the DB is unreachable or the check times out.";

fn validation_error_response() -> Value {
    json!({
        "description": "Validation Error",
        "content": {"application/json": {"schema": {"$ref": "#/components/schemas/HTTPValidationError"}}}
    })
}

fn ok_json(schema: Value) -> Value {
    json!({"description": "Successful Response", "content": {"application/json": {"schema": schema}}})
}

fn path_param(name: &str, title: &str, uuid: bool) -> Value {
    let schema = if uuid {
        json!({"type": "string", "format": "uuid", "title": title})
    } else {
        json!({"type": "string", "title": title})
    };
    json!({"name": name, "in": "path", "required": true, "schema": schema})
}

pub fn openapi() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {"title": TITLE, "version": "0.1.0"},
        "paths": {
            "/api/v1/sticky/pins": {"get": {
                "summary": "List Pins",
                "description": LIST_PINS_DESCRIPTION,
                "operationId": "list_pins_api_v1_sticky_pins_get",
                "parameters": [
                    {"name": "limit", "in": "query", "required": false,
                     "schema": {"type": "integer", "maximum": 100, "minimum": 1, "default": 50, "title": "Limit"}},
                    {"name": "offset", "in": "query", "required": false,
                     "schema": {"type": "integer", "minimum": 0, "default": 0, "title": "Offset"}},
                    {"name": "includeUnpinned", "in": "query", "required": false,
                     "schema": {"type": "boolean", "default": false, "title": "Includeunpinned"}}
                ],
                "responses": {
                    "200": ok_json(json!({"type": "array", "items": {"$ref": "#/components/schemas/StickyPinDTO"},
                        "title": "Response List Pins Api V1 Sticky Pins Get"})),
                    "422": validation_error_response()
                }
            }},
            "/api/v1/sticky/pins/{task_id}/ack-delivery": {"post": {
                "summary": "Ack Delivery",
                "description": ACK_DESCRIPTION,
                "operationId": "ack_delivery_api_v1_sticky_pins__task_id__ack_delivery_post",
                "parameters": [path_param("task_id", "Task Id", false)],
                "responses": {
                    "204": {"description": "Successful Response"},
                    "422": validation_error_response()
                }
            }},
            "/api/v1/sticky/pins/{task_id}": {
                "put": {
                    "summary": "Pin Task",
                    "description": PIN_DESCRIPTION,
                    "operationId": "pin_task_api_v1_sticky_pins__task_id__put",
                    "parameters": [path_param("task_id", "Task Id", true)],
                    "responses": {
                        "200": ok_json(json!({"$ref": "#/components/schemas/PinStateDTO"})),
                        "422": validation_error_response()
                    }
                },
                "delete": {
                    "summary": "Unpin Task",
                    "description": UNPIN_DESCRIPTION,
                    "operationId": "unpin_task_api_v1_sticky_pins__task_id__delete",
                    "parameters": [path_param("task_id", "Task Id", true)],
                    "responses": {
                        "200": ok_json(json!({"$ref": "#/components/schemas/PinStateDTO"})),
                        "422": validation_error_response()
                    }
                }
            },
            "/internal/pins/undelivered": {"get": {
                "summary": "Undelivered",
                "description": UNDELIVERED_DESCRIPTION,
                "operationId": "undelivered_internal_pins_undelivered_get",
                "parameters": [
                    {"name": "older_than_s", "in": "query", "required": false,
                     "schema": {"type": "integer", "maximum": 86400, "minimum": 0, "default": 300, "title": "Older Than S"}},
                    {"name": "limit", "in": "query", "required": false,
                     "schema": {"type": "integer", "maximum": 500, "minimum": 1, "default": 100, "title": "Limit"}},
                    {"name": "X-Internal-Token", "in": "header", "required": false,
                     "schema": {"type": "string", "default": "", "title": "X-Internal-Token"}}
                ],
                "responses": {
                    "200": ok_json(json!({"type": "array", "items": {"$ref": "#/components/schemas/UndeliveredPinDTO"},
                        "title": "Response Undelivered Internal Pins Undelivered Get"})),
                    "422": validation_error_response()
                }
            }},
            "/healthz": {"get": {
                "summary": "Healthz",
                "operationId": "healthz_healthz_get",
                "responses": {"200": ok_json(json!({}))}
            }},
            "/readyz": {"get": {
                "summary": "Readyz",
                "description": READYZ_DESCRIPTION,
                "operationId": "readyz_readyz_get",
                "responses": {"200": ok_json(json!({}))}
            }}
        },
        "components": {"schemas": {
            "HTTPValidationError": {
                "properties": {"detail": {"items": {"$ref": "#/components/schemas/ValidationError"},
                                          "type": "array", "title": "Detail"}},
                "type": "object", "title": "HTTPValidationError"
            },
            "PinStateDTO": {
                "properties": {
                    "taskId": {"type": "string", "title": "Taskid"},
                    "state": {"type": "string", "title": "State"},
                    "pinState": {"type": "string", "title": "Pinstate"},
                    "status": {"type": "string", "title": "Status"},
                    "updatedAt": {"type": "string", "title": "Updatedat"}
                },
                "type": "object",
                "required": ["taskId", "state", "pinState", "status", "updatedAt"],
                "title": "PinStateDTO",
                "description": "The authoritative answer to PUT/DELETE /sticky/pins/{task_id}."
            },
            "StickyPinDTO": {
                "properties": {
                    "taskId": {"type": "string", "title": "Taskid"},
                    "orgId": {"type": "string", "title": "Orgid"},
                    "assigneeId": {"type": "string", "title": "Assigneeid"},
                    "senderId": {"anyOf": [{"type": "string"}, {"type": "null"}], "title": "Senderid"},
                    "assigneeStatus": {"type": "string", "title": "Assigneestatus"},
                    "statusVersion": {"type": "integer", "title": "Statusversion"},
                    "openedAt": {"type": "string", "title": "Openedat"},
                    "lastDeliveredAt": {"anyOf": [{"type": "string"}, {"type": "null"}], "title": "Lastdeliveredat"},
                    "pinState": {"type": "string", "title": "Pinstate", "default": "PINNED"},
                    "pinStateUpdatedAt": {"anyOf": [{"type": "string"}, {"type": "null"}], "title": "Pinstateupdatedat"}
                },
                "type": "object",
                "required": ["taskId", "orgId", "assigneeId", "assigneeStatus", "statusVersion", "openedAt"],
                "title": "StickyPinDTO",
                "description": "One open commitment, as the client needs to see it."
            },
            "UndeliveredPinDTO": {
                "properties": {
                    "taskId": {"type": "string", "title": "Taskid"},
                    "orgId": {"type": "string", "title": "Orgid"},
                    "assigneeId": {"type": "string", "title": "Assigneeid"},
                    "openedAt": {"type": "string", "title": "Openedat"},
                    "deliveryAttempts": {"type": "integer", "title": "Deliveryattempts"}
                },
                "type": "object",
                "required": ["taskId", "orgId", "assigneeId", "openedAt", "deliveryAttempts"],
                "title": "UndeliveredPinDTO",
                "description": "An open pin nobody has confirmed receiving \u{2014} sticky-relay's input."
            },
            "ValidationError": {
                "properties": {
                    "loc": {"items": {"anyOf": [{"type": "string"}, {"type": "integer"}]},
                            "type": "array", "title": "Location"},
                    "msg": {"type": "string", "title": "Message"},
                    "type": {"type": "string", "title": "Error Type"}
                },
                "type": "object", "required": ["loc", "msg", "type"], "title": "ValidationError"
            }
        }}
    })
}

/// FastAPI `get_swagger_ui_html` (CDN assets, as the legacy).
pub fn swagger_html() -> String {
    format!(
        "\n    <!DOCTYPE html>\n    <html>\n    <head>\n    <link type=\"text/css\" rel=\"stylesheet\" href=\"https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css\">\n    <link rel=\"shortcut icon\" href=\"https://fastapi.tiangolo.com/img/favicon.png\">\n    <title>{TITLE} - Swagger UI</title>\n    </head>\n    <body>\n    <div id=\"swagger-ui\">\n    </div>\n    <script src=\"https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js\"></script>\n    <!-- `SwaggerUIBundle` is now available on the page -->\n    <script>\n    const ui = SwaggerUIBundle({{\n        url: '/openapi.json',\n    \"dom_id\": \"#swagger-ui\",\n\"layout\": \"BaseLayout\",\n\"deepLinking\": true,\n\"showExtensions\": true,\n\"showCommonExtensions\": true,\noauth2RedirectUrl: window.location.origin + '/docs/oauth2-redirect',\n    presets: [\n        SwaggerUIBundle.presets.apis,\n        SwaggerUIBundle.SwaggerUIStandalonePreset\n        ],\n    }})\n    </script>\n    </body>\n    </html>\n    "
    )
}

/// FastAPI `get_redoc_html`.
pub fn redoc_html() -> String {
    format!(
        "\n    <!DOCTYPE html>\n    <html>\n    <head>\n    <title>{TITLE} - ReDoc</title>\n    <!-- needed for adaptive design -->\n    <meta charset=\"utf-8\"/>\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n    <link href=\"https://fonts.googleapis.com/css?family=Montserrat:300,400,700|Roboto:300,400,700\" rel=\"stylesheet\">\n    <link rel=\"shortcut icon\" href=\"https://fastapi.tiangolo.com/img/favicon.png\">\n    <style>\n      body {{\n        margin: 0;\n        padding: 0;\n      }}\n    </style>\n    </head>\n    <body>\n    <noscript>\n        ReDoc requires Javascript to function. Please enable it to browse the documentation.\n    </noscript>\n    <redoc spec-url=\"/openapi.json\"></redoc>\n    <script src=\"https://cdn.jsdelivr.net/npm/redoc@2/bundles/redoc.standalone.js\"> </script>\n    </body>\n    </html>\n    "
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_names_every_public_operation_and_schema() {
        let doc = openapi();
        let paths = doc["paths"].as_object().expect("paths");
        for path in [
            "/api/v1/sticky/pins",
            "/api/v1/sticky/pins/{task_id}",
            "/api/v1/sticky/pins/{task_id}/ack-delivery",
            "/internal/pins/undelivered",
            "/healthz",
            "/readyz",
        ] {
            assert!(paths.contains_key(path), "{path}");
        }
        assert!(
            !paths.contains_key("/metrics"),
            "the scrape route is include_in_schema=False"
        );
        let schemas = doc["components"]["schemas"].as_object().expect("schemas");
        assert_eq!(schemas.len(), 5);
        assert_eq!(doc["openapi"], "3.1.0");
    }

    #[test]
    fn html_pages_point_at_the_schema_route() {
        assert!(swagger_html().contains("url: '/openapi.json'"));
        assert!(redoc_html().contains("spec-url=\"/openapi.json\""));
    }
}
