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

# Carton #248: a repeat install replaces the lib, but nothing in it the install didn't put
# there; with --path vendor, the vendor/cache of `carton bundle` stays
subtest 'an install keeps the files it did not put in the lib' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install");
    my %mine = ('notes.txt' => "mine\n", 'bin/mine' => "#!/bin/sh\n", 'lib/App.pm' => "1;\n");
    $app->dir->child("local/$_")->touchpath->spew($mine{$_}) for keys %mine;
    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
    $app->run_ok("install");
    ok $app->dir->child('local/lib/perl5/Class/Tiny.pm')->exists, "the new module is in local/";
    is $app->dir->child("local/$_")->slurp, $mine{$_}, "local/$_ is kept" for sort keys %mine;

    $app->run_ok("bundle");
    my $tarball = $app->dir->child('vendor/cache/modules/02packages.details.txt.gz');
    ok $tarball->exists, "bundled";
    $app->run_ok("install", "--path", "vendor");
    ok $app->dir->child('vendor/lib/perl5/Class/Tiny.pm')->exists, "installed into vendor/";
    ok $tarball->exists, "... keeping vendor/cache";
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install", "--path", "vendor");
    ok !$app->dir->child('vendor/lib/perl5/Class/Tiny.pm')->exists, "a repeat install replaces the modules";
    ok $tarball->exists, "... and keeps vendor/cache";
    $app->run_ok("install", "--path", "vendor", "--cached");
};

sub snapshot_text { $_[0]->dir->child('cpanfile.snapshot')->slurp }

done_testing;
