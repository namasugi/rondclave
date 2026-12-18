"""SDK boundary test with a fake session and no HTTP."""
import asyncio
import hashlib
import unittest

from pilot_inbox import PilotTurn

AGENT="muse-pilot-fixture"
SIDE="00000000-0000-4000-8000-000000000001"
EVENT={"type":"inbox.ready","agent_id":AGENT,"batch_id":"a"*64,"channel_id":"b"*64}

class FakeTurn(PilotTurn):
    def __init__(self, side=SIDE):
        super().__init__("https://fixture.invalid","mg1_"+"1"*64,AGENT,side,lambda:True)
        self.calls=[]

    def _call(self, op, args):
        self.calls.append((op,args.copy()))
        return {
            "claim":{"status":"claimed","batch_id":EVENT["batch_id"],"claim_id":"c"*64,
                "route_id":"d"*64,"side_chat_hash":hashlib.sha256(SIDE.encode()).hexdigest()},
            "authorize":{"status":"authorized","batch_id":EVENT["batch_id"],"claim_id":"c"*64,
                "route_id":"d"*64,"side_chat_hash":hashlib.sha256(SIDE.encode()).hexdigest()},
            "page":{"status":"page","body":"marker","receipt":"e"*64},
            "finish":{"status":"finished"},
        }[op]

class Provider:
    def __init__(self): self.sent=[]
    def owned(self): return True
    async def send_chat(self, text, session_id):
        self.sent.append((text,session_id))
        return {"is_thread":True,"session_id":session_id}

async def exists(side): return side==SIDE
async def missing(side): return False

class Proof(unittest.TestCase):
    def test_acceptance_not_read_and_no_duplicate(self):
        turn,provider=FakeTurn(),Provider()
        self.assertTrue(asyncio.run(turn.wake(provider,EVENT,lambda a:a,exists)))
        self.assertEqual([item[1] for item in provider.sent],[SIDE])
        self.assertFalse(turn.received.is_set())
        self.assertFalse(turn.finished.is_set())
        self.assertEqual(turn.command("rondclave.pilot_read",{}),{"body":"marker"})
        self.assertEqual(turn.command("rondclave.pilot_finish",{}),{"status":"finished"})
        self.assertTrue(turn.received.is_set() and turn.finished.is_set())
        self.assertEqual([item[0] for item in turn.calls],["claim","authorize","page","finish"])
        with self.assertRaises(ValueError): asyncio.run(turn.wake(provider,EVENT,lambda a:a,exists))
        self.assertEqual(len(provider.sent),1)

    def test_wrong_private_hash_or_missing_chat_never_sends(self):
        provider=Provider()
        for side, verifier in [(SIDE,missing),("00000000-0000-4000-8000-000000000002",exists)]:
            turn=FakeTurn(side)
            with self.assertRaises(ConnectionError): asyncio.run(turn.wake(provider,EVENT,lambda a:a,verifier))
        self.assertEqual(provider.sent,[])

if __name__=="__main__":
    unittest.main()
