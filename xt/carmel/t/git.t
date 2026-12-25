# bead: cpanfile `git => URL, ref => REF` builds that commit into the artifact repository.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "no git" unless `git --version` =~ /git/;

my $app = cli();

# a dist in a git repo: v1 tagged, then a v2 commit
my $repo = $app->dir->child('Gt-Dist.git');
$repo->child('lib/Bead/XT')->mkpath;
$repo->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::Gt", VERSION_FROM => "lib/Bead/XT/Gt.pm");\n});
my $pm = $repo->child('lib/Bead/XT/Gt.pm');
$pm->spew(qq{package Bead::XT::Gt;\nour \$VERSION = "1";\n1;\n});
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
$pm->spew(qq{package Bead::XT::Gt;\nour \$VERSION = "2";\n1;\n});
system(@git, "commit", "-qam", "two") == 0 or die;

$app->write_cpanfile(<<"EOF");
requires 'Bead::XT::Gt', git => 'file://$repo', ref => 'v1';
EOF
$app->run_ok("install");
$app->run_ok("exec", "perl", "-MBead::XT::Gt", "-e", 'print $Bead::XT::Gt::VERSION');
is $app->stdout, "1", "the ref's version";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Bead::XT::Gt 1/;

done_testing;
