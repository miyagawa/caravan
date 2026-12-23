package Carmel::Preload;
use strict;

unless (%Carmel::Setup::) {
    require Carp;
    Carp::croak("Can't detect Carmel environment. You have to use Carmel::Preload under `carmel exec` or after `use Carmel::Setup`");
}

sub import {
    my($class, @phase) = @_;

    my $modules = $class->required_modules(@phase);
    while (my($module, $version) = each %$modules) {
        next if $module eq 'perl';
        (my $file = "$module.pm") =~ s{::}{/}g;
        require $file;
    }

    1;
}

sub required_modules {
    my($class, @phase) = @_;

    my %modules;
    for my $phase ('runtime', @phase) {
        %modules = (%modules, %{Carmel::Setup->environment->{prereqs}{$phase}{requires} || {}});
    }

    \%modules
}

1;
