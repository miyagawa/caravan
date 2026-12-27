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

# Carton #105, #292: the global options work after the command too, but not past the
# command exec runs
subtest 'global options after the command' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install", "--verbose");
    like $app->stdout, qr{^Installing .*/Try/Tiny\.pm$}m, "install --verbose lists the files";
    $app->run_ok("install", "--no-verbose");
    unlike $app->stdout, qr{Try/Tiny\.pm}, "--no-verbose doesn't";
    $app->run_ok("list", "-v");
    like $app->stdout, qr/^carton v/, "-v is the version";
    $app->run_ok("exec", "--verbose", "perl", "-e", 'print "@ARGV\n"', "--", "--verbose", "-v");
    is $app->stdout, "--verbose -v\n", "exec's command keeps its own";
};

# Carton #99: a git URL where the module name goes says to use git =>, and no error talks
# about artifacts, which Carton has none of
subtest 'a git URL as the module name' => sub {
    my $app = cli();
    my $url = "file://" . $app->dir->child('none/repo.git');
    $app->write_cpanfile("requires '$url';\n");
    $app->run_fails("install");
    like $app->stderr, qr/^\Q$url\E is a git URL, not a module name\. Name the module and give the URL with git:\n  requires 'Your::Module', git => '\Q$url\E';$/m, "says to use git =>";
    unlike $app->stderr, qr/artifact/, "... and nothing about artifacts";
};

# Carton #243: help install says the dependencies' tests aren't run, and where to run them;
# run is the same as exec
subtest 'help' => sub {
    my $app = cli();
    $app->run_ok("help", "install");
    like $app->stdout, qr/the dependencies' tests aren't run\. To run them, use `bead test-deps`/;
    $app->run_ok("help");
    like $app->stdout, qr/\brun is\s+the same as exec\./;
};

sub snapshot_text { $_[0]->dir->child('cpanfile.snapshot')->slurp }

done_testing;
