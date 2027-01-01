const meta = JSON.parse(mellowMeta);
const state = Object.getOwnPropertyDescriptor(globalThis, Symbol.for("app.mellownext.signin"))?.value;
if (!state || state.session !== meta.session) return "Refused";
switch (meta.action) {
    case "stop": state.stop(); return "Stopped";
    case "drop": state.drop(meta.offer); return "Dropped";
    case "read": return state.read();
    case "renew": return state.renew();
    case "take": return state.take(meta.offer);
    case "capture": return state.capture(meta.ticket);
    case "prepare": return state.prepare(meta);
    case "fill": {
        const values = {};
        for (const role of meta.roles) {
            switch (role) {
                case "Username": values.Username = mellowUsername; break;
                case "CurrentPassword": values.CurrentPassword = mellowCurrentPassword; break;
                case "NewPassword": values.NewPassword = mellowNewPassword; break;
                case "Confirmation": values.Confirmation = mellowConfirmation; break;
                case "Code": values.Code = mellowCode; break;
                default: return "Refused";
            }
        }
        return state.fill(meta.ticket, values);
    }
}
return "Refused";
