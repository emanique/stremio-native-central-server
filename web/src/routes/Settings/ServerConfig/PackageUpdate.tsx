import React, { useCallback, useEffect, useState } from 'react';
import Group from '../components/Group';
import Row from '../components/Row';
import RowButton from '../components/RowButton';
import styles from './ServerConfig.less';

type Update = { supported: boolean, current: string, latest?: string | null, available?: boolean, state?: string | null };

const describe = (update: Update) => {
    if (update.state === 'requested' || update.state === 'waiting') {
        return 'Pedida: instala quando ninguém estiver a ver nem a fazer legendas.';
    }
    if (update.state === 'installing') {
        return 'A instalar. O servidor volta dentro de alguns minutos.';
    }
    if (update.state) {
        return `A última atualização falhou (${update.state.replace(/^failed: /, '')}).`;
    }
    if (update.available) {
        return `Há a versão ${update.latest}. Instalada: ${update.current}.`;
    }
    return update.latest ? `Está atualizado (${update.current}).` : `Versão ${update.current}. Não foi possível ver se há outra.`;
};

/** Shown only on an installation that can update itself. */
const PackageUpdate = ({ base }: { base: string }) => {
    const [update, setUpdate] = useState<Update | null>(null);
    const [asking, setAsking] = useState(false);
    const [refused, setRefused] = useState<string | null>(null);

    const refresh = useCallback(async () => {
        const r = await fetch(`${base}/package-update`).catch(() => null);
        if (r?.ok) setUpdate(await r.json());
    }, [base]);

    useEffect(() => {
        refresh();
        const timer = setInterval(refresh, 10000);
        return () => clearInterval(timer);
    }, [refresh]);

    const install = useCallback(async () => {
        setAsking(false);
        const r = await fetch(`${base}/package-update`, { method: 'POST' }).catch(() => null);
        setRefused(r?.ok ? null : `O pedido de atualização não foi aceite (${r ? r.status : 'sem resposta'}).`);
        refresh();
    }, [base, refresh]);

    if (!update?.supported) return null;

    const busy = update.state === 'requested' || update.state === 'waiting' || update.state === 'installing';
    return (
        <React.Fragment>
            <Group>
                <Row label={'Atualização'} description={refused ?? describe(update)}>
                    {update.available && !busy && <RowButton label={'Atualizar'} variant={'primary'} onClick={() => setAsking(true)} />}
                </Row>
            </Group>
            {
                asking &&
                    <div className={styles['overlay']} onClick={() => setAsking(false)}>
                        <div className={styles['dialog']} onClick={(e) => e.stopPropagation()}>
                            <div className={styles['dialog-title']}>{`Atualizar para ${update.latest}?`}</div>
                            <p className={styles['dialog-text']}>A cache e as definições ficam. A instalação espera que ninguém esteja a ver e o servidor fica parado alguns minutos.</p>
                            <div className={styles['dialog-actions']}>
                                <RowButton label={'Cancelar'} onClick={() => setAsking(false)} />
                                <RowButton label={'Atualizar'} variant={'primary'} onClick={install} />
                            </div>
                        </div>
                    </div>
            }
        </React.Fragment>
    );
};

export default PackageUpdate;
