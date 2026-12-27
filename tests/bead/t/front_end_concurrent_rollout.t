# bead: two `bead carton install` (or `bead carmel rollout`) at once in one project both
# succeed: the swap of the new lib into local/ doesn't race
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name) = @_;
    my $dir = "$src/Bead-Race$name-0.01";
    system("mkdir", "-p", "$dir/lib/Bead", "$dir/bin") == 0 or die;
    Path::Tiny->new("$dir/lib/Bead/Race$name.pm")->spew("package Bead::Race$name;\nour \$VERSION = '0.01';\n1;\n");
    Path::Tiny->new("$dir/bin/race-$name")->spew("#!/usr/bin/perl\nprint 1;\n");
    Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::Race$name', VERSION => '0.01', EXE_FILES => ['bin/race-$name']);\n");
    system("tar", "czf", "$dir.tar.gz", "-C", $src, "Bead-Race$name-0.01") == 0 or die;
    "$dir.tar.gz";
}
my %d = map { $_ => dist($_) } qw(A B);
my $ROUNDS = 10;

# both at once; their exit codes
sub pair {
    my ($app, @cmd) = @_;
    my $cmd = join " ", map { "'$_'" } $bead, @cmd;
    $app->cmd("sh", "-c", "($cmd >a.out 2>&1; echo \$? >a.rc) & ($cmd >b.out 2>&1; echo \$? >b.rc) & wait");
    my @rc = map { 0 + $app->dir->child("$_.rc")->slurp } qw(a b);
    my $out = join "", map { $app->dir->child("$_.out")->slurp } qw(a b);
    (\@rc, $out);
}

for my $case (["carton install", sub { 1 }, qw(carton install)], ["carmel rollout", sub { $_[0]->cmd_ok($bead, "carmel", "install") }, qw(carmel rollout)]) {
    my ($name, $setup, @cmd) = @$case;
    subtest $name => sub {
        my $app = cli(clean => 1);
        $app->write_cpanfile("requires 'Bead::RaceA', url => 'file://$d{A}';\nrequires 'Bead::RaceB', url => 'file://$d{B}';\n");
        # built once, so the rounds only roll out
        $app->cmd_ok($bead, "carton", "install") if $cmd[0] eq "carton";
        $setup->($app);
        my @failed;
        for my $round (1 .. $ROUNDS) {
            $app->clean_local;
            my ($rc, $out) = pair($app, @cmd);
            push @failed, "round $round: exit @$rc\n$out" if grep { $_ != 0 } @$rc;
        }
        is scalar(@failed), 0, "both `bead $name` succeed in each of $ROUNDS rounds" or diag $failed[0];
        ok -e $app->dir->child("local/lib/perl5/Bead/RaceA.pm"), "local/ is complete";
    };
}

done_testing;
