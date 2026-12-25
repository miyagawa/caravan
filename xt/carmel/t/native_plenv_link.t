# bead: perls bead has are linked into plenv's versions (as plenv's download plugins do),
# so plenv's `perl` shim runs the version .perl-version names. bead perl list shows such
# a link once; a version plenv has of its own, or a link to elsewhere, is left alone;
# BEAD_NO_PLENV_LINK=1 turns it off; uninstall removes only bead's link.
use strict;
use Test::More;
use Path::Tiny;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "symlinks" if $^O eq 'MSWin32';
my $bead = Bead::XT::bead_bin();

# a fake perl: the perl running the tests, behind a wrapper
sub fake_perl {
    my $dir = path(shift)->child("bin");
    $dir->mkpath;
    $dir->child("perl")->spew("#!/bin/sh\nexec $^X \"\$@\"\n");
    chmod 0755, $dir->child("perl");
}

# a plenv root, never the user's: versions/, and a `plenv` on PATH that logs its commands
sub plenv_root {
    my $root = Path::Tiny->tempdir;
    $root->child("versions")->mkpath;
    $root->child("bin")->mkpath;
    $root->child("bin/plenv")->spew("#!/bin/sh\necho \"\$\@\" >> $root/plenv.log\n");
    chmod 0755, $root->child("bin/plenv");
    $root;
}

delete local $ENV{BEAD_NO_PLENV_LINK};

{
    my $app = cli(clean => 1);
    my $perls = $app->dir->child(".state/bead-home/perls");
    fake_perl($perls->child($_)) for qw(5.98.0.1 5.98.0.2 5.97.0.1 5.96.0.1);
    my $plenv = plenv_root();
    fake_perl($plenv->child("versions/5.97.0"));             # plenv's own 5.97.0
    my $elsewhere = Path::Tiny->tempdir;
    fake_perl($elsewhere);
    symlink "$elsewhere", $plenv->child("versions/5.96.0");  # a link bead didn't make
    local $ENV{PLENV_ROOT} = "$plenv";
    local $ENV{PATH} = "$plenv/bin:$ENV{PATH}";

    $app->cmd_ok($bead, "perl", "pin", "5.98");
    my $link = $plenv->child("versions/5.98.0");
    ok -l $link, "pin links bead's perl into plenv" or diag $app->stderr;
    is path(readlink $link)->realpath, $perls->child("5.98.0.2")->realpath, "to the newest build of it";
    like $app->stderr, qr/Linked perl 5\.98\.0\.2 into plenv as 5\.98\.0/;
    unlike $app->stderr, qr/has no version named/, "no plenv warning";
    ok -x $link->child("bin/perl"), "plenv's version runs bead's perl";
    like $plenv->child("plenv.log")->slurp, qr/^rehash$/m, "plenv rehash";

    $app->cmd_ok($bead, "perl", "list");
    my @lines = grep /^. 5\.98/, split /\n/, $app->stdout;
    is scalar(@lines), 2, "bead perl list shows bead's two 5.98 builds once each" or diag $app->stdout;
    ok !(grep /plenv/, @lines), "not again as plenv's";
    like $app->stdout, qr/5\.97\.0\s+plenv/, "plenv's own perls are listed";

    $app->cmd_ok($bead, "perl", "pin", "5.97.0");
    ok -d $plenv->child("versions/5.97.0") && !-l $plenv->child("versions/5.97.0"), "plenv's own 5.97.0 is left alone";

    $app->cmd_ok($bead, "perl", "pin", "5.96");
    is readlink($plenv->child("versions/5.96.0")), "$elsewhere", "a link to elsewhere is left alone";
    like $app->stderr, qr/plenv's 5\.96\.0 is a link to .*: leaving it/;

    $app->cmd_ok($bead, "perl", "uninstall", "5.98.0.2");
    is path(readlink $link)->realpath, $perls->child("5.98.0.1")->realpath, "uninstall points the link at the build left";
    $app->cmd_ok($bead, "perl", "uninstall", "5.98.0.1");
    ok !-e $link && !-l $link, "and removes it with the last one";
    $app->cmd_ok($bead, "perl", "uninstall", "5.96.0.1");
    is readlink($plenv->child("versions/5.96.0")), "$elsewhere", "uninstall leaves a link bead didn't make";
}

{
    my $app = cli(clean => 1);
    fake_perl($app->dir->child(".state/bead-home/perls/5.98.0.1"));
    my $plenv = plenv_root();
    local $ENV{PLENV_ROOT} = "$plenv";
    local $ENV{PATH} = "$plenv/bin:$ENV{PATH}";
    local $ENV{BEAD_NO_PLENV_LINK} = 1;
    $app->cmd_ok($bead, "perl", "pin", "5.98");
    ok !-e $plenv->child("versions/5.98.0"), "BEAD_NO_PLENV_LINK=1: no link";
    like $app->stderr, qr/plenv reads \.perl-version as well and has no version named 5\.98\.0/, "and the plenv warning";
}

{
    my $app = cli(clean => 1);
    fake_perl($app->dir->child(".state/bead-home/perls/5.98.0.1"));
    my $tmp = Path::Tiny->tempdir;
    my $plenv = plenv_root();
    local $ENV{PLENV_ROOT} = "$tmp/no-plenv";
    local $ENV{PATH} = "$plenv/bin:$ENV{PATH}";
    $app->cmd_ok($bead, "perl", "pin", "5.98");
    ok !-e "$tmp/no-plenv", "a plenv root that doesn't exist isn't created";
}

done_testing;
