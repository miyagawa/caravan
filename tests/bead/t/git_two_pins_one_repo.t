# bead cpm / bead cpanm: a cpanfile that takes two packages of one dist from the same git
# repository installs it, with no failed clone: the two requirements don't clone into
# one directory at once
use strict;
use Test::More;
use Bead::Test;
use Path::Tiny;

plan skip_all => "no git" unless `git --version` =~ /git/;

my $bead = Bead::Test::bead_bin();
my $home = path(Bead::Test::tempdir());
delete local $ENV{PERL_CPANM_OPT};
delete local $ENV{PERL_CPM_OPT};

my $repo = $home->child('Bead-Test-Two.git');
my %files = (
    'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Two", VERSION => "1");\n},
    'lib/Bead/Test/Two.pm' => qq{package Bead::Test::Two;\nour \$VERSION = "1";\n1;\n},
    'lib/Bead/Test/Two/Extra.pm' => qq{package Bead::Test::Two::Extra;\nour \$VERSION = "1";\n1;\n},
);
for (keys %files) { $repo->child($_)->parent->mkpath; $repo->child($_)->spew($files{$_}) }
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 && system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;

my $cpanfile = "requires 'Bead::Test::Two', git => 'file://$repo';\nrequires 'Bead::Test::Two::Extra', git => 'file://$repo';\n";

# a few times each: the two clones race
for my $n (1 .. 3) {
    my $app = $home->child("cpm$n");
    $app->mkpath;
    $app->child('cpanfile')->spew($cpanfile);
    local $ENV{BEAD_HOME} = "$home/bead-cpm$n";
    local $ENV{PERL_CPANM_HOME} = "$home/cpanm-cpm$n";
    my $out = `cd $app && $bead cpm install 2>&1`;
    is $?, 0, "bead cpm install ($n)" or diag $out;
    unlike $out, qr/^FAIL /m, "nothing failed ($n)";
    ok -f $app->child('local/lib/perl5/Bead/Test/Two/Extra.pm'), "installed ($n)";
}

for my $n (1 .. 3) {
    my $app = $home->child("cpanm$n");
    $app->mkpath;
    $app->child('cpanfile')->spew($cpanfile);
    local $ENV{BEAD_HOME} = "$home/bead-cpanm$n";
    local $ENV{PERL_CPANM_HOME} = "$home/cpanm-cpanm$n";
    my $out = `cd $app && $bead cpanm -n -L $app/local --installdeps . 2>&1`;
    is $?, 0, "bead cpanm --installdeps ($n)" or diag $out;
    unlike $out, qr/Failed cloning git repository/, "no failed clone ($n)";
    ok -f $app->child('local/lib/perl5/Bead/Test/Two/Extra.pm'), "installed ($n)";
}

done_testing;
