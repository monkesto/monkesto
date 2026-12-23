let nextChallenge;

async function signin(button) {
    const flash = document.getElementById('flash_message');
    const form = document.getElementById('auth-form');
    button.disabled = true;
    flash.textContent = '';

    try {
        const challengeData = document.getElementById('challenge-data');
        const challenge = nextChallenge === undefined
            ? JSON.parse(challengeData?.textContent ?? 'null')
            : nextChallenge;
        if (!challenge) {
            flash.textContent = 'No sign-in challenge is available. Refresh the page to try again.';
            return;
        }

        const publicKey = {
            ...challenge.publicKey,
            challenge: Base64.toUint8Array(challenge.publicKey.challenge),
            allowCredentials: challenge.publicKey.allowCredentials?.map(credential => ({
                ...credential,
                id: Base64.toUint8Array(credential.id)
            }))
        };

        let assertion;
        try {
            assertion = await navigator.credentials.get({ publicKey });
        } catch (error) {
            flash.textContent = 'Authentication failed: ' + error.message;
            return;
        }

        const encode = buffer => Base64.fromUint8Array(new Uint8Array(buffer), true);
        const credential = {
            id: assertion.id,
            rawId: encode(assertion.rawId),
            type: assertion.type,
            response: {
                authenticatorData: encode(assertion.response.authenticatorData),
                clientDataJSON: encode(assertion.response.clientDataJSON),
                signature: encode(assertion.response.signature),
                userHandle: assertion.response.userHandle === null ? null : encode(assertion.response.userHandle)
            }
        };

        const body = new URLSearchParams(new FormData(form));
        body.set('credential', JSON.stringify(credential));
        const response = await fetch(form.action, {
            method: 'POST',
            headers: { Accept: 'application/json' },
            body
        });

        // Older server instances may still return a redirect during rollout.
        if (response.redirected && response.ok) {
            window.location.assign(response.url);
            return;
        }

        const result = await response.json();
        if (!response.ok) {
            nextChallenge = result.challenge ?? null;
            flash.textContent = result.message;
            return;
        }

        window.location.assign(result.next);
    } catch (error) {
        console.error('Sign-in request failed:', error);
        flash.textContent = 'Couldn’t complete sign-in. Refresh the page to try again.';
    } finally {
        button.disabled = false;
    }
}
