# bead-only: open Carton issues checked against bead (PER-80)
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

# Carton #265: Module::Find 0.09's Find.pm has a UTF-8 BOM and CRLF line endings
subtest 'a .pm with a BOM and CRLF' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Module::Find', '== 0.09';\n");
    $app->run_ok("install");
    like snapshot_text($app), qr/^      Module::Find 0\.09$/m, "the snapshot has Module::Find 0.09";
    $app->run_ok("bundle");
    ok -f ($app->dir . "/vendor/cache/authors/id/C/CR/CRENZ/Module-Find-0.09.tar.gz"), "bundled";
};

# Carton #274: pinning Mail::Mailer recorded MailTools twice (the pin and the latest)
subtest 'a dist pinned through one of its modules is recorded once' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Mail::Mailer', '== 2.18';\n");
    $app->run_ok("install");
    my @mailtools = snapshot_text($app) =~ /^  (MailTools-\S+)$/mg;
    is_deeply \@mailtools, ['MailTools-2.18'], "one MailTools in the snapshot";
};

sub snapshot_text { $_[0]->dir->child('cpanfile.snapshot')->slurp }

done_testing;
