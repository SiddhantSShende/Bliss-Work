from __future__ import annotations

from decimal import Decimal

from pydantic import BaseModel, Field, field_validator


class BalanceResponse(BaseModel):
    orgId: str
    balance: int


class ReconcileResponse(BaseModel):
    orgId: str
    storedBalance: int
    computedBalance: int
    matches: bool


class LedgerEntryDTO(BaseModel):
    id: str
    delta: int
    balanceAfter: int
    reason: str
    referenceType: str | None = None
    referenceId: str | None = None
    createdAt: str


class PackageDTO(BaseModel):
    id: str
    name: str
    credits: int
    priceCents: int
    currency: str
    active: bool


class CreatePackageRequest(BaseModel):
    name: str = Field(min_length=1, max_length=200)
    credits: int = Field(gt=0, le=1_000_000)
    priceCents: int = Field(ge=0, le=100_000_000)
    currency: str = Field(default="usd")


class UpdatePackageRequest(BaseModel):
    name: str | None = Field(default=None, min_length=1, max_length=200)
    credits: int | None = Field(default=None, gt=0, le=1_000_000)
    priceCents: int | None = Field(default=None, ge=0, le=100_000_000)
    active: bool | None = None


class PricingEntryDTO(BaseModel):
    key: str
    value: object
    updatedAt: str
    updatedBy: str | None = None


class UpdatePricingRequest(BaseModel):
    value: object


class QuoteRequest(BaseModel):
    credits: int = Field(gt=0, le=1_000_000)
    displayCurrency: str | None = Field(default=None, max_length=8)


class QuoteResponse(BaseModel):
    credits: int
    baseUsd: str
    baseInr: str
    gstInr: str
    totalPayableInr: str
    displayCurrency: str | None = None
    displayCurrencyAmount: str | None = None
    fxRate: str
    fxSource: str
    minCredits: int


class InitiatePurchaseRequest(BaseModel):
    credits: int = Field(gt=0, le=1_000_000)
    displayCurrency: str | None = Field(default=None, max_length=8)


class ConfirmPurchaseRequest(BaseModel):
    razorpayOrderId: str
    razorpayPaymentId: str
    razorpaySignature: str


class PurchaseResponse(BaseModel):
    id: str
    status: str
    credits: int
    baseInrCents: int
    gstInrCents: int
    totalPayableInrCents: int
    displayCurrency: str | None = None
    displayCurrencyAmount: str | None = None
    gatewayOrderId: str | None = None
    razorpayKeyId: str | None = None
    gatewayEnabled: bool
    idempotencyKey: str | None = None


class DonationRequest(BaseModel):
    """Only the amount. Everything else AEIV needs (organisation, donor, e-mail) is read from the
    authenticated session when the hand-over token is signed, never from this body. The cap that applies
    is DONATION_MAX_USD (routes/donations.py); 1,000,000 is the contract's own ceiling."""

    amountUsd: Decimal = Field(ge=Decimal("1"), le=Decimal("1000000"))

    @field_validator("amountUsd")
    @classmethod
    def validate_cent_precision(cls, value: Decimal) -> Decimal:
        if value.as_tuple().exponent < -2:
            raise ValueError("donation amount must be in whole cents")
        return value


class DonationResponse(BaseModel):
    id: str
    # pending | completed | refunded | partially_refunded | disputed (| failed: rows of the earlier
    # direct-Razorpay flow only; AEIV announces no failure).
    status: str
    amountUsd: str
    amountMinor: int
    currency: str
    amountRefundedMinor: int = 0
    # AEIV's reference for the payment, and Razorpay's payment id once paid -- the
    # "transaction reference" the donor sees on the confirmation.
    aeivReference: str | None = None
    transactionReference: str | None = None
    createdAt: str
    completedAt: str | None = None
    updatedAt: str
    # "aeiv" for donations paid on AEIV's hosted checkout; "razorpay" for the earlier direct flow
    # (history only: those can no longer be paid from here).
    provider: str = "aeiv"
