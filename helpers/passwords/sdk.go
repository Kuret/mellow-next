//go:build desktop && !fake && (cgo || windows)

package main

import (
	"context"
	"errors"

	op "github.com/1password/onepassword-sdk-go"
)

const version = "mellow-passwords " + helperVersion + " " + protocol + " onepassword-sdk-go " + sdkVersion

type desktop struct{ client *op.Client }

func newBackend() backend { return &desktop{} }

// Do not inspect free-form SDK errors, even for classification.
func classify(err error) fault {
	var expired *op.DesktopSessionExpiredError
	var auth *op.AuthExpiredError
	switch {
	case err == nil:
		return ""
	case errors.As(err, &expired):
		return locked
	case errors.As(err, &auth):
		return denied
	default:
		return unavailable
	}
}

func (d *desktop) connect(ctx context.Context, selector, appVersion string) fault {
	client, err := op.NewClient(ctx, op.WithDesktopAppIntegration(selector), op.WithIntegrationInfo("Mellow Next", appVersion))
	if err == nil {
		d.client = client
	}
	return classify(err)
}

func (d *desktop) vaults(ctx context.Context) ([]vaultInfo, fault) {
	details := true
	vs, err := d.client.Vaults().List(ctx, op.VaultListParams{DecryptDetails: &details})
	if err != nil {
		return nil, classify(err)
	}
	out := make([]vaultInfo, len(vs))
	for i, v := range vs {
		out[i] = vaultInfo{vault{v.ID, v.Title}, v.ContentVersion, v.AttributeVersion}
	}
	return out, ""
}

func websites(sites []op.Website) []website {
	out := make([]website, len(sites))
	for i, s := range sites {
		behavior := never
		switch s.AutofillBehavior {
		case op.AutofillBehaviorAnywhereOnWebsite:
			behavior = anywhere
		case op.AutofillBehaviorExactDomain:
			behavior = exact
		}
		out[i] = website{s.URL, behavior}
	}
	return out
}

func (d *desktop) list(ctx context.Context, vault string) ([]overview, fault) {
	items, err := d.client.Items().List(ctx, vault)
	if err != nil {
		return nil, classify(err)
	}
	out := make([]overview, 0, len(items))
	for _, i := range items {
		if i.State == op.ItemStateActive && i.Category == op.ItemCategoryLogin {
			out = append(out, overview{i.VaultID, i.ID, i.Title, i.UpdatedAt, websites(i.Websites), true})
		}
	}
	return out, ""
}

func path(r reference) string { return "op://" + r.Vault + "/" + r.Item + "/" }

func (d *desktop) names(ctx context.Context, refs []reference) ([]*string, fault) {
	paths := make([]string, len(refs))
	for i, r := range refs {
		paths[i] = path(r) + "username"
	}
	result, err := d.client.Secrets().ResolveAll(ctx, paths)
	if err != nil {
		return nil, classify(err)
	}
	out := make([]*string, len(paths))
	for i, p := range paths {
		a := result.IndividualResponses[p]
		if v := a.Content; a.Error == nil && v != nil && v.VaultID == refs[i].Vault && v.ItemID == refs[i].Item {
			out[i] = &v.Secret
		}
	}
	return out, ""
}

func (d *desktop) read(ctx context.Context, r reference) (login, fault) {
	// The SDK's Get result is an active item. Only list overviews have State.
	i, err := d.client.Items().Get(ctx, r.Vault, r.Item)
	if err != nil {
		return login{}, classify(err)
	}
	l := login{overview: overview{i.VaultID, i.ID, i.Title, i.UpdatedAt, websites(i.Websites), i.Category == op.ItemCategoryLogin}, version: i.Version}
	for _, f := range i.Fields {
		if f.ID != "username" && f.ID != "password" && f.FieldType != op.ItemFieldTypeTOTP {
			continue
		}
		var section string
		if f.SectionID != nil {
			section = *f.SectionID
		}
		result := field{id: f.ID, section: section, kind: string(f.FieldType)}
		if f.FieldType != op.ItemFieldTypeTOTP {
			result.value = f.Value
		} else if f.Details != nil {
			// Value contains the seed. Only use the code computed for this item version.
			if otp := f.Details.OTP(); otp != nil && otp.ErrorMessage == nil && otp.Code != nil {
				result.code = *otp.Code
			}
		}
		l.fields = append(l.fields, result)
	}
	return l, ""
}

func (d *desktop) create(ctx context.Context, s saveRequest, password []byte) (string, fault) {
	// VaultOverview has no effective write permission. The service enforces
	// permission at Create. Any error after dispatch has an uncertain outcome.
	i, err := d.client.Items().Create(ctx, op.ItemCreateParams{
		Category: op.ItemCategoryLogin, VaultID: s.Vault, Title: s.Title,
		Websites: []op.Website{{Label: "website", URL: s.Origin, AutofillBehavior: op.AutofillBehaviorExactDomain}},
		Fields: []op.ItemField{
			{ID: "username", Title: "username", FieldType: op.ItemFieldTypeText, Value: s.Username},
			{ID: "password", Title: "password", FieldType: op.ItemFieldTypeConcealed, Value: string(password)},
		},
	})
	if err != nil || i.VaultID != s.Vault || i.Category != op.ItemCategoryLogin {
		return "", unknown
	}
	return i.ID, ""
}
